# The signed policy chain

Authoritative policy is an append-only chain of signed records (`ARCHITECTURE.md` §4.6). It is the only place a grant can come from: the runtime authorizes nothing from the catalogue, from a file on disk or from a client's word.

[record.schema.json](record.schema.json) defines the record and every payload; [records.json](records.json) is the registry of payload kinds, what each one supersedes and whether it needs human presence.

**In the chain:** every decision in that registry, and the `file_move` records the runtime appends itself when it moves what the store held into the command files once ([approval.md](approval.md#buttons), [schedules.md](../scheduling/schedules.md#moving-existing-schedules-into-the-files)). A `file_move` grants nothing the person didn't approve: it carries their approval of a version over to that version with the member the move wrote, so the trust root of the carried-over approval is the signed chain and not a table beside it. **Not in the chain:** the catalogue cache, run history, captured output, artifacts, confirmations and dispatch records. Losing any of those grants nothing, and history loss is shown as history loss.

## Record shape

A record holds its format version, a sequence number, the previous record's hash, a timestamp, the payload and a message authentication code over the rest.

- **Sequence numbers** start at 1 and increase by exactly 1. No number is reused or skipped.
- **`previous_hash`** is the record hash of record `seq - 1`. For `seq` 1 it is 64 `0` digits.
- **Canonical bytes.** Both hashed forms are JSON serialized as the `format` area defines ([digests.md](../format/digests.md#serialization)): UTF-8, no insignificant whitespace, members sorted by their names' bytes.
- **The signing input** is the record with its `mac` member removed, in canonical bytes ([record.schema.json](record.schema.json)'s `signing_input`).
- **The code** is HMAC-SHA256 under the chain key over the ASCII label, a zero byte and the signing input:

  ```text
  "overcoil-policy-record-1" 0x00 signing_input
  ```

  It is written as base64url without padding (RFC 4648 §5) and compared in constant time.
- **The record hash** is the SHA-256 of the whole record, `mac` included, in canonical bytes, written as 64 lowercase hexadecimal digits. Chaining the code as well as the payload means an altered code breaks the link as surely as an altered payload.
- **Timestamps are data, not order.** `recorded_at` is the runtime's wall clock when the record was appended. Verification never uses it, so setting the clock cannot make a chain verify or fail.

`fixtures/chain.json` carries a fake key and every record's signing input as hexadecimal bytes, so the construction can be checked without Overcoil code. From `spec/policy/fixtures/`:

```sh
python3 - <<'EOF'
import base64, hashlib, hmac, json
d = json.load(open("chain.json"))
key = base64.urlsafe_b64decode(d["key"]["value"] + "=")
for name, chain in d["chains"].items():
    for record, vector in zip(chain["records"], chain["vectors"]):
        signed = bytes.fromhex(vector["signing_input_hex"])
        code = hmac.new(key, b"overcoil-policy-record-1\x00" + signed, hashlib.sha256).digest()
        whole = json.dumps(record, sort_keys=True, separators=(",", ":")).encode()
        print(name, record["seq"],
              base64.urlsafe_b64encode(code).decode().rstrip("=") == record["mac"],
              hashlib.sha256(whole).hexdigest() == vector["record_hash"])
EOF
```

## Key and head

- **The key** is 256 bits, generated on first run from a cryptographically secure source and stored in the login keychain, reachable only by Overcoil's signed executables.
- **The head** holds the sequence number and record hash of the latest record.
  It is stored in the keychain beside the key and written in the same commit as the record it describes.
- **Every read of either is non-interactive** ([gates.md](gates.md#keychain-reads-on-a-dispatch-path)). A read that cannot complete without asking a person is a failure, not a wait.
- **The key is never replaced over existing records** except through recovery, which a person authorizes with presence. Recovery's new key takes the place of the key item whether or not it reads, and the head's with it: an item the runtime can't read, such as one a build under another designated requirement created, is deleted without being read ([layout.md](../storage/layout.md#the-keychain)).

## Appending and verifying

- **Appending** writes the record and updates the keychain head in one transaction. A decision that needs human presence consumes its challenge in the same transaction.
- **The runtime verifies the whole chain at startup**, each new record as it is written, and the records a dispatch depends on inside the dispatch transaction ([dispatch.md](dispatch.md#the-dispatch-transaction)).
- **Verifying a chain** walks the records in sequence order and, for each one in turn, checks that it validates against the schema, that its sequence number is one more than the last (and 1 for the first), that its `previous_hash` is the previous record's record hash (64 zero digits for the first), and that its code verifies under the key. Afterwards it checks that the last record's sequence number and record hash equal the keychain head.
- **The first check that fails decides the cause**, and the lockdown names the sequence number it failed at. Later records are not examined.


## Lockdown

Any failure of that verification puts Overcoil into lockdown with the cause the record schema's `lockdown_cause` names.

| Cause | The observation |
|---|---|
| `record_altered` | A record's code does not verify under the key, or a record fails the schema, at the sequence number it claims or, when it claims none, its position |
| `chain_broken` | A `previous_hash` does not match, or a sequence number is missing, repeated or out of order |
| `head_behind` | The last record's sequence number is lower than the keychain head's, or its hash differs at the same number; also a chain ahead of its head, and records with no head at all |
| `key_missing` | The keychain holds no chain key |
| `key_unreadable` | The key or the head is present but cannot be read without asking a person, the key is not 32 bytes, or the head is not the schema's `head` |

Each observation that is not plainly one of the others is decided fail-closed: whatever the chain and the keychain disagree about, the result is lockdown, never a chain that verifies.

In lockdown, nothing dispatches, every gate refuses with `integrity_lockdown`, schedules pause, and the app explains which cause was observed. Editing, inserting, deleting, reordering or rolling back a record produces one of the first three causes, so none of them can quietly widen what Overcoil will run.

- **Lockdown lasts** until a person recovers. A key or a record that comes back does not end it while the runtime serves; a runtime started again verifies from scratch.
- **Every surface reports it.** `runtime.status` carries the cause and when the runtime observed it, for every principal ([operations.md](../protocol/operations.md#runtimestatus)). On the protocol endpoint every other operation answers `integrity_lockdown` with the cause; on the approval endpoint every operation does, the read `admission.forecast` included, except the reads `run.pending` and `client.pending`, recovery itself and the others [decisions.md](decisions.md#where-they-are-served) names.

## Recovery

Recovery is a human decision that needs presence ([presence.md](presence.md)), made with `decision.recover` ([decisions.md](decisions.md#decisionrecover)) and only in lockdown. It never repairs the old chain: it closes it as evidence and starts a new one.

1. The person sees the cause, and reviews the commands, schedules, clients and roots that the store shows.
2. The person chooses a resolution, and authenticates for the `integrity_recovery` payload that names it.
3. Overcoil closes the current chain with the cause, and starts a new chain whose record 1 is that payload: the replaced chain's head, its sequence number, the cause and the resolution.
4. The replaced chain's records are kept as evidence. They are never verified again as a chain and never authorize anything. The one use the runtime makes of them afterwards is to offer, after a re-trust, the commands whose files are unchanged for the person to approve again ([below](#unchanged-commands-after-a-re-trust)), and an offer grants nothing.

The two resolutions:

| Resolution | The key | What the new chain holds after record 1 | Afterwards |
|---|---|---|---|
| `retrust` | The current key when the keychain holds one that reads; otherwise a new one | Every record of the replaced chain that passes the schema, in order, each with its payload and `recorded_at`, signed again under the key, except the approvals: `admission`, `run_policy`, `schedule_enablement` and `file_move` records are left out, and so are `folder_history`, `capability_grant`, `signer_trust`, `folder_reviewer` and `script_review` records, `output_folder_registration` records and their revocations, a record that fails the schema and an `integrity_recovery` record | Roots, client enrollments, profiles, disables and other revocations hold again. No approval does: every command that needs approval, and every schedule of one, needs review until the person approves its version again. A `low` command needs none, so it runs again once the person has recovered. No capability granted apart does either: the person grants it again |
| `reset` | A new key, generated as on first run | A `profile_deletion` for every profile the store holds, at its current revision, a deleted one's included, so no revision of a name is reused | Nothing carries over. Every command needs review, and every admission, enrollment, registration and enablement that is to hold again is appended as a new record |

- **[Output folders](../storage/output-folders.md#evidence-and-recovery)** require new registration after either resolution. Resolve the affected command roots and their exclusions with the person before resuming discovery. Never derive permissions or a complete exclusion set from a damaged chain.

- **Every approval is reviewed again** after either resolution: no admission, run policy or schedule enablement survives a recovery, so no command that needs approval runs until the person approves it again. Approving unchanged commands together is such a review: the person sees every command with the approval the replaced chain recorded, and each one approved is a new admission in the new chain.
- **Re-trusting is the person's statement**, not a verification. After a `record_altered` or `chain_broken` cause, the re-trusted roots, enrollments and profiles include whatever changed them; the app shows the cause before the person decides, and presence binds the choice.
- **The replaced chain's head** is the record hash and sequence number of its last stored record, computed from the stored value, or 64 zero digits and 0 when it held none.
- **Refused outside lockdown.** With nothing to recover from, `decision.recover` and a challenge naming a recovery answer `not_in_lockdown` ([errors.json](errors.json)) and change nothing.

### Eligibility after replacement

Neither recovery mode carries signer trust, reviewer grants or script reviews into force. Retain old records as evidence only.
A fresh grant must name the current chain and registered folder where applicable. Recompute [eligibility](eligibility.md), discarding earlier pending work. Recovery cannot clear an independent pause or revive an old request.

### Unchanged commands after a re-trust

The replaced chain can't be trusted: that is why it was replaced. Its records are still the only account of what the person approved before, and most of them are exactly what Overcoil wrote. So after a re-trust the runtime offers a command for re-approval together with others when the file is the one an approval in the replaced chain named. It never takes that approval as a fact. The offer is a command's **prior approval**, which the app principal reads on the command's object ([operations.md](../protocol/operations.md#prior-approval)) and the person accepts or not with [`decision.admit`](decisions.md#re-approving-unchanged-commands-together).

**Which records count.** Only records of the chain the current chain's record 1 replaced, and only those that pass the schema and whose code verifies under the chain key in force, each checked on its own. Their order and links are not verified again. A reset generates a new key, and so does a re-trust that found no readable key; under a new key no record verifies, so after either no command has a prior approval.

**A command has a prior approval** when every one of these holds, and none otherwise. While `approval.offer_unchanged_after_recovery` is false in force on the current chain, which a re-trust carries its `setting_change` records into, no command has one, so each is approved again on its own:

1. **The current chain began with a re-trust**: its record 1 is an `integrity_recovery` with resolution `retrust`.
2. **Every record of the replaced chain that names the command is one that counts.** That covers every record whose payload names the command's ID, and every record whose payload names one of the command's schedules. A stored record that names them and fails the schema or doesn't verify leaves the command with no prior approval. The runtime never falls back to an earlier record of the same command.
3. **Its approval in the replaced chain was in force at the end of that chain.** The latest `admission` naming the command has a generation that no later `revocation` in that chain covers. The policy, target and scope it carried are the latest `run_policy` for that generation, when one follows it, and otherwise the admission's own.
4. **Nothing has been decided about it since.** The current chain holds no `admission` for the command.
5. **The file is the one that approval named.** The catalogue lists exactly one present, valid file for the command ID, not archived. Its executable digest, parameter schema digest, source root and path are the ones the admission names, and the admission's root is a current registration in the current chain. An admission a `file_move` of the replaced chain moved names the digest that record wrote, as the gates read it ([schedules.md](../scheduling/schedules.md#moving-existing-schedules-into-the-files)); the record counts under rule 2.
6. **Its profiles are unchanged.** Every profile the admission names resolves now at the revision it names.
7. **Its examples didn't last fail.** The status the runtime holds for that executable digest and the current examples revision isn't `failed`; an override belongs to a review. While `approval.failing_examples_need_override` is false in force for the command, approving over a failure needs no override, so this rule doesn't apply to it ([decisions.md](decisions.md#decisionadmit)).
8. **It isn't a flow.** A flow's admission pins generations of its children in the replaced chain, which no admission in the current chain names, so a flow is reviewed on its own ([flows.md](flows.md)).

**What it holds.** The prior approval reports what the replaced chain recorded for the command:

- the generation and when it was recorded;
- the policy, target and scope in force at the end of that chain, as in rule 3;
- the profiles and secret grants of the admission.

It names no schedule to reconnect: a command's schedules are its file's, so the re-approval is their enablement as any approval of a version is ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). The lockdown paused every enabled schedule, and an approval leaves a pause as it is, so each stays paused until the person resumes it. A pause recorded in the replaced chain isn't carried into the new one.

**What it doesn't establish.** A record that verifies was written by Overcoil, but the cause of the lockdown may have removed or altered a later one. A `chain_broken` or `head_behind` cause can mean a missing record, and a `record_altered` record may have named the command before it was altered. So a revocation, a narrower run policy or a pause the person made after the record shown may be missing. The app says so beside the offer, and the person's re-approval, a new admission they make while seeing every member, is what authorizes runs again.

## What the chain does and does not buy

- **It buys** that policy cannot be changed silently. A record edited, inserted, removed, reordered or rolled back behind Overcoil's back stops Overcoil rather than granting something nobody approved.
- **It does not buy** isolation from a hostile program running as the same user (`ARCHITECTURE.md` §4.1). Such a program can delete the store or the keychain item. It cannot forge a record without the key, and deleting either ends in lockdown, not in a run.
- **Consumption state is not signed.** Which confirmation was used and which scope a run relied on live in the store with the rest of the run history, because they are history. Their protection is the runtime's own single-use accounting, not the chain.

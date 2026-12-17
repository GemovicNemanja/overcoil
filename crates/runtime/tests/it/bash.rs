//! `bash` commands over the real socket, from preview and request to result: the bundled Bash's
//! real invocation in `run.preview`, the run through the gates and the boundary, the built
//! environment, the version on the run, the script file removed with the job, a command whose
//! `env` names a protected variable refused, and a runtime with no usable Bash refusing to prepare.
//!
//! The runs need a Bash 5, which `overcoil_fixtures::bash::locate` finds: the pinned build when
//! `make bash` has run, otherwise a system Bash 5. With neither, each test that needs one prints
//! `SKIPPED` and its reason and returns.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_fixtures::bash::locate_or_skip;
use overcoil_runtime::platform;
use overcoil_runtime::serve::start;
use overcoil_runtime::support::Paths;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp, base_command};

const SCRIPT: &str = "printf 'zero=%s\\n' \"$0\"\nprintf 'args=%s\\n' \"$#\"\nprintf 'bash=%s\\n' \"$BASH\"\nprintf 'word=%s\\n' \"$OC_WORD\"\nenv | LC_ALL=C sort | sed 's/^/env:/'\nexit 0\n";

/// The command files, admissions and reads the tests share.
#[cfg(test)]
mod helpers {
    use super::*;

    /// The base command with a `bash` block, another ID and name, and extra frontmatter.
    pub fn bash_command(id_suffix: &str, name: &str, frontmatter: &str, script: &str) -> Vec<u8> {
        let text = String::from_utf8(base_command()).unwrap();
        text.replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            &format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}"),
        )
        .replace("name: base-command", &format!("name: {name}"))
        .replace("params:\n", &format!("{frontmatter}params:\n"))
        .replace(
            "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
            &format!("```bash\n{script}```"),
        )
        .into_bytes()
    }

    /// Writes and admits each command under `allow_scoped` with any valid inputs.
    pub fn admit_all(temp: &Temp, commands: &[(&str, &[u8])]) {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes) in commands {
            temp.write_command(name, bytes);
            temp.admit(
                &mut store,
                &format!("{name}.md"),
                bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
    }

    pub async fn request(
        client: &mut Client,
        command: &str,
        request_id: &str,
    ) -> Result<String, String> {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {"word": "hi there"}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        match (response.result, response.error) {
            (Some(result), _) => Ok(result["run_id"].as_str().unwrap().to_owned()),
            (_, Some(error)) => Err(error.code),
            _ => Err("no answer".to_owned()),
        }
    }

    pub async fn stdout_of(client: &mut Client, run_id: &str) -> String {
        let output = client
            .call("run.output", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap();
        output["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|chunk| chunk["stream"] == "stdout")
            .map(|chunk| chunk["data"].as_str().unwrap())
            .collect()
    }

    pub fn line<'a>(text: &'a str, key: &str) -> &'a str {
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("{key} missing from:\n{text}"))
    }
}

use helpers::*;

#[tokio::test]
async fn a_bash_command_runs_from_request_to_result_under_the_bundled_bash() {
    let Some(bash) =
        locate_or_skip("a_bash_command_runs_from_request_to_result_under_the_bundled_bash")
    else {
        return;
    };
    let temp = Temp::new();
    admit_all(
        &temp,
        &[
            ("script", &bash_command("0031", "script", "", SCRIPT)),
            ("base", &base_command()),
        ],
    );
    let mut config = temp.config();
    config.bash_dir = Some(bash.dir.clone());
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    // The preview names the bundled Bash and the invocation up to the script file, which exists
    // only once a run does.
    let preview = client
        .call(
            "run.preview",
            json!({"command": "script", "inputs": {"word": "hi there"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let resolved = &preview["resolved"];
    let bash_path = bash.path.to_str().unwrap();
    assert_eq!(resolved["runner"], "bash");
    assert_eq!(resolved["executable"], bash_path);
    assert_eq!(
        resolved["argv"],
        json!([bash_path, "--noprofile", "--norc"])
    );
    assert_eq!(preview["unresolved"], json!([]));
    let path = resolved["environment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variable| variable["name"] == "PATH")
        .unwrap();
    // The bundled Bash directory, then the baseline directories, a repeated one kept only at its
    // first position (`spec/environment/profiles.md`): a system Bash in `/bin` takes `/bin` first.
    let mut expected: Vec<String> = Vec::new();
    for dir in [
        bash.dir.display().to_string(),
        "/usr/bin".to_owned(),
        "/bin".to_owned(),
        "/usr/sbin".to_owned(),
        "/sbin".to_owned(),
    ] {
        if !expected.contains(&dir) {
            expected.push(dir);
        }
    }
    assert_eq!(path["value"], expected.join(":"));

    let run_id = request(&mut client, "script", "bash-1").await.unwrap();
    let run: Map<String, Value> = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(
        run["bash_version"],
        bash.version.as_str(),
        "the version is on the run"
    );
    assert_eq!(run["process_outcome"]["exit_code"], 0);
    let out = stdout_of(&mut client, &run_id).await;
    let script = Paths::under(&temp.support).script_of(&run_id);
    assert_eq!(line(&out, "zero"), script.to_str().unwrap());
    assert_eq!(line(&out, "args"), "0");
    assert_eq!(line(&out, "bash"), bash_path);
    assert_eq!(line(&out, "word"), "hi there");
    assert!(!script.exists(), "the script file is removed with the job");
    let mut names: Vec<&str> = out
        .lines()
        .filter_map(|line| line.strip_prefix("env:"))
        .map(|line| line.split('=').next().unwrap())
        .filter(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "HOME",
            "LANG",
            "LOGNAME",
            "OC_ARTIFACT_DIR",
            "OC_RESULT",
            "OC_RUN_ID",
            "OC_STATE_DIR",
            "OC_WORD",
            "PATH",
            "TMPDIR",
            "USER"
        ],
        "nothing is inherited from the runtime"
    );
    let user = platform::login_user().unwrap();
    assert!(out.contains(&format!("env:HOME={}\n", user.home.display())));

    // An argv run starts no Bash, so it records no version.
    let argv_run = request(&mut client, "base-command", "argv-1")
        .await
        .unwrap();
    let argv_run = client.wait_for_run(&argv_run).await;
    assert_eq!(argv_run["state"], "succeeded");
    assert_eq!(argv_run["bash_version"], Value::Null);
    running.stop().await;
}

#[tokio::test]
async fn a_protected_name_in_env_is_refused_before_a_process_exists() {
    let Some(bash) = locate_or_skip("a_protected_name_in_env_is_refused_before_a_process_exists")
    else {
        return;
    };
    let temp = Temp::new();
    let marker = temp.root.join("sourced");
    let startup = temp.root.join("startup.sh");
    std::fs::write(&startup, format!("touch '{}'\n", marker.display())).unwrap();
    let frontmatter = format!("env:\n  BASH_ENV: {}\n", startup.display());
    admit_all(
        &temp,
        &[(
            "hostile",
            &bash_command("0032", "hostile", &frontmatter, "printf ran\n"),
        )],
    );
    let mut config = temp.config();
    config.bash_dir = Some(bash.dir.clone());
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let preview = client
        .call(
            "run.preview",
            json!({"command": "hostile", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(preview.code, "command_invalid");
    assert_eq!(
        request(&mut client, "hostile", "hostile-1").await,
        Err("command_invalid".to_owned())
    );
    assert!(!marker.exists(), "BASH_ENV's file was never read");
    running.stop().await;
}

#[tokio::test]
async fn without_a_usable_bundled_bash_a_bash_command_is_refused_at_preparation() {
    let temp = Temp::new();
    admit_all(
        &temp,
        &[(
            "script",
            &bash_command("0033", "script", "", "printf ran\n"),
        )],
    );
    // The default configuration names no Bash directory; the second names one with no Bash.
    for bash_dir in [None, Some(temp.root.clone())] {
        let mut config = temp.config();
        config.bash_dir = bash_dir.clone();
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        let refused = client
            .call(
                "run.request",
                json!({"command": "script", "inputs": {}, "expected_schema_digest": null}),
                Some(&format!("no-bash-{}", bash_dir.is_some())),
            )
            .await
            .error
            .unwrap();
        assert_eq!(refused.code, "internal_error");
        assert!(
            refused.message.contains("bundled Bash"),
            "{}",
            refused.message
        );
        running.stop().await;
    }
}

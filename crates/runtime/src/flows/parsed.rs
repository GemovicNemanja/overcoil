//! The plan of each flow's captured source, parsed once per flow's run instead of at every
//! reading of its view, which the coordinator makes at every move (`flows::read_view_any`).
//!
//! **Never served for other bytes.** Every reading of a flow's view reads the source its boundary
//! captured from the store, as `spec/storage/transactions.md` (flows) has each evaluation do.
//! What is kept is only the plan parsed from those bytes, with the flow's parameters, handed out
//! again while a reading finds the very bytes it was parsed from, compared in full. Other bytes
//! are parsed again and replace it, and a source the store no longer holds has no plan whatever
//! is kept, since nothing kept is asked for one. So every evaluation decides from what the rows
//! hold at that reading, as parsing at every reading would, and a restart, which keeps nothing of
//! this, parses the same plan again.
//!
//! **Kept while the flow runs.** Each evaluation of the running flows keeps only theirs
//! (`flows::evaluate_running`), so a flow's plan is dropped at the first evaluation after its
//! end; a flow read after its end, for the detached runs it handed off, is parsed again then.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use overcoil_format::v2;

use super::plan::Plan;

/// What the parse of a flow's captured source gave.
#[derive(Debug, Clone, Default)]
pub(crate) struct Parsed {
    /// The flow's plan; none when the source isn't a flow the coordinator runs.
    pub plan: Option<Arc<Plan>>,
    /// The parameters the flow declares; none without a plan.
    pub params: Arc<Vec<v2::Parameter>>,
}

/// One flow's parse, with the bytes it was parsed from.
struct Kept {
    source: Vec<u8>,
    parsed: Parsed,
}

/// The plans of the flows' captured sources, by the flow's run ID.
#[derive(Default)]
pub(crate) struct FlowPlans {
    kept: Mutex<HashMap<String, Arc<Kept>>>,
    /// What the readings of each flow's view made, which a test reads to know they don't grow
    /// with its step runs. Only a debug build counts them, and keeps them past the flow's end.
    #[cfg(debug_assertions)]
    reads: Mutex<HashMap<String, crate::serve::FlowReads>>,
}

impl FlowPlans {
    /// The plan of `source`, the source the boundary of the flow's run `flow_run_id` captured, as
    /// a reading of its view found it in the store just now: the plan kept for these bytes, or,
    /// when none is, the plan parsed from them, which is kept in place of any other.
    pub(crate) fn of(&self, flow_run_id: &str, source: Vec<u8>) -> Parsed {
        let kept = self
            .kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(flow_run_id)
            .cloned();
        if let Some(kept) = kept.filter(|kept| kept.source == source) {
            return kept.parsed.clone();
        }
        let parsed = match super::parse_plan(&source) {
            Some((plan, params)) => Parsed {
                plan: Some(Arc::new(plan)),
                params: Arc::new(params),
            },
            None => Parsed::default(),
        };
        #[cfg(debug_assertions)]
        self.count(flow_run_id, |reads| reads.parses += 1);
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                flow_run_id.to_owned(),
                Arc::new(Kept {
                    source,
                    parsed: parsed.clone(),
                }),
            );
        parsed
    }

    /// Keeps the plans of the flows' runs `running` and drops every other.
    pub(crate) fn keep_only(&self, running: &[String]) {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|flow_run_id, _| running.contains(flow_run_id));
    }

    /// Counts one reading of the view of the flow's run `flow_run_id`, which made `made` reads of
    /// the store.
    #[cfg(debug_assertions)]
    pub(crate) fn count_reading(&self, flow_run_id: &str, made: u64) {
        self.count(flow_run_id, |reads| {
            reads.views += 1;
            reads.reads.insert(made);
        });
    }

    /// What the readings of the view of the flow's run `flow_run_id` made so far.
    #[cfg(debug_assertions)]
    pub(crate) fn reads_of(&self, flow_run_id: &str) -> crate::serve::FlowReads {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(flow_run_id)
            .cloned()
            .unwrap_or_default()
    }

    #[cfg(debug_assertions)]
    fn count(&self, flow_run_id: &str, add: impl FnOnce(&mut crate::serve::FlowReads)) {
        add(self
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(flow_run_id.to_owned())
            .or_default());
    }

    /// Whether a plan is kept for the flow's run `flow_run_id`.
    #[cfg(all(test, debug_assertions))]
    fn keeps(&self, flow_run_id: &str) -> bool {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(flow_run_id)
    }
}

// The tests read the parses a debug build counts.
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    /// A flow source whose one step calls the child `child`, declaring the parameter `param`.
    fn source(child: &str, param: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1\"\nname: flow\n\
             title: A flow\nrisk: low\ntimeout_seconds: 60\nparams:\n  - name: {param}\n    \
             type: text\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\nsteps:\n  - id: \
             only\n    command: {{id: \"{child}\"}}\n```\n"
        )
        .into_bytes()
    }

    const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001";
    const OTHER_CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0002";

    fn child_of(parsed: &Parsed) -> Option<String> {
        parsed
            .plan
            .as_ref()
            .and_then(|plan| plan.steps.first())
            .map(|step| step.child.clone())
    }

    fn param_of(parsed: &Parsed) -> Option<String> {
        parsed.params.first().map(|param| param.name().to_owned())
    }

    #[test]
    fn the_same_bytes_are_parsed_once_and_other_bytes_again() {
        let plans = FlowPlans::default();
        let first = plans.of("run_1", source(CHILD, "word"));
        assert_eq!(child_of(&first).as_deref(), Some(CHILD));
        assert_eq!(param_of(&first).as_deref(), Some("word"));
        let again = plans.of("run_1", source(CHILD, "word"));
        assert!(
            Arc::ptr_eq(first.plan.as_ref().unwrap(), again.plan.as_ref().unwrap()),
            "the kept plan is handed out again for the same bytes"
        );
        assert_eq!(plans.reads_of("run_1").parses, 1);

        // Bytes that differ are never answered with the kept plan.
        let changed = plans.of("run_1", source(OTHER_CHILD, "text"));
        assert_eq!(child_of(&changed).as_deref(), Some(OTHER_CHILD));
        assert_eq!(param_of(&changed).as_deref(), Some("text"));
        assert_eq!(plans.reads_of("run_1").parses, 2);
        // Nor are the bytes kept first, once others replaced them.
        let back = plans.of("run_1", source(CHILD, "word"));
        assert_eq!(child_of(&back).as_deref(), Some(CHILD));
        assert_eq!(plans.reads_of("run_1").parses, 3);
    }

    #[test]
    fn a_source_that_isnt_a_flow_has_no_plan_until_its_bytes_are_one() {
        let plans = FlowPlans::default();
        let none = plans.of("run_1", b"not a command file".to_vec());
        assert!(none.plan.is_none());
        assert!(none.params.is_empty());
        assert!(
            plans
                .of("run_1", b"not a command file".to_vec())
                .plan
                .is_none()
        );
        assert_eq!(plans.reads_of("run_1").parses, 1);
        let flow = plans.of("run_1", source(CHILD, "word"));
        assert_eq!(child_of(&flow).as_deref(), Some(CHILD));
        assert_eq!(plans.reads_of("run_1").parses, 2);
    }

    #[test]
    fn each_flows_run_keeps_its_own_plan_until_it_no_longer_runs() {
        let plans = FlowPlans::default();
        plans.of("run_1", source(CHILD, "word"));
        let other = plans.of("run_2", source(OTHER_CHILD, "word"));
        assert_eq!(child_of(&other).as_deref(), Some(OTHER_CHILD));
        assert_eq!(
            child_of(&plans.of("run_1", source(CHILD, "word"))).as_deref(),
            Some(CHILD)
        );
        assert_eq!(plans.reads_of("run_1").parses, 1);
        assert_eq!(plans.reads_of("run_2").parses, 1);

        plans.keep_only(&["run_2".to_owned()]);
        assert!(!plans.keeps("run_1"));
        assert!(plans.keeps("run_2"));
        plans.of("run_1", source(CHILD, "word"));
        assert_eq!(
            plans.reads_of("run_1").parses,
            2,
            "a flow read again after it stopped running is parsed again"
        );
    }
}

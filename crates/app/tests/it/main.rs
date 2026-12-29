//! The `app` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`AGENTS.md` §6).

// Declared under cfg(test) so clippy treats their helpers as test code (AGENTS.md §5).
#[cfg(test)]
mod host_cleanup;
#[cfg(test)]
mod support;

mod agents;
mod approval;
mod background;
mod bindings;
mod canvas_engine;
mod chips;
mod cleanup;
mod client;
mod command_runs;
mod commands_run;
mod confirm_on_open;
mod connecting;
mod copied;
mod copies;
mod decision_window;
mod document;
mod error_text;
mod finishing;
mod fix_press;
mod fix_with;
mod flow_approval;
mod flow_steps;
mod full_disk_access;
mod hosts;
mod inner_flow;
mod login_item;
mod long_content;
mod long_steps;
mod low_risk;
mod menu_links;
mod move_to_applications;
mod named_runs;
mod needs_you_order;
mod notifications;
mod notifications_row;
mod offer_rows;
mod presence;
mod presence_settings;
mod presence_text;
mod press_sequence;
mod programs;
mod raising;
mod raycast;
mod reapproval;
mod recovery;
mod refresh_reads;
mod refusals;
mod result_details;
mod result_files;
mod run_again;
mod schedule_edit;
mod schedules_window;
mod settings_page;
mod settings_problems;
mod setup;
mod several_runs;
mod stop_run;
mod stream_deck;
mod updates;
mod waits;
mod what_changed;
mod windows;
mod windows_stay;

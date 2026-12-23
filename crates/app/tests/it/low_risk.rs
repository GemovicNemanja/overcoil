//! The words on low-risk commands and the person's one choice about them
//! (`spec/design/core-screens.md`, low-risk commands; `spec/policy/eligibility.md`, the setting
//! and setup): the box on setup's folder step, what Set up records of it and what it writes once
//! a folder is registered; the words each page shows by the approval settings in force; and the
//! switch under an agent host in the Connections window, whose grant always asks for Touch ID.

use crate::support;

use overcoil_app::core::{
    Action, AgentConfiguration, AgentHost, AppWindow, Decision, DecisionBody, DecisionPage, Effect,
    SetupBody, SetupCheckView, SetupPage, SetupTool, WindowAction,
};
use overcoil_protocol::decisions::SettingChange;
use overcoil_protocol::ops::{ApprovalSettings, Capability, ClientRequestKind};
use overcoil_protocol::presence::PresenceSettings;
use serde_json::json;
use support::{Core, World, shared};

use crate::connecting::helpers::{Support, opened, press, row, sent};
use crate::decision_window::helpers::{
    naming_secret, page_of, pending_request, proposed, refreshed,
};
use crate::setup::helpers::{Home, at_page, first_run, presence, window};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const ALWAYS: ApprovalSettings = ApprovalSettings {
        always: true,
        access: false,
        secret: false,
        other: false,
    };
    pub const ACCESS: ApprovalSettings = ApprovalSettings {
        always: false,
        access: true,
        secret: false,
        other: false,
    };
    pub const SECRET: ApprovalSettings = ApprovalSettings {
        always: false,
        access: false,
        secret: true,
        other: false,
    };
    pub const OTHER: ApprovalSettings = ApprovalSettings {
        always: false,
        access: false,
        secret: false,
        other: true,
    };

    /// What the Secrets window and a missing secret's page say while a value other than the
    /// person's one choice asks.
    pub const EXCEPT_WINDOW: &str = "Low-risk commands can use one by its name without asking you, except where you chose to be asked.";
    pub const EXCEPT_FOOTER: &str = "Low-risk commands that name it can use it right away, except where you chose to be asked.\nOthers wait for your approval.";

    /// The box on the folder step, when it shows.
    pub fn choice(app: &Core) -> Option<SetupCheckView> {
        let SetupBody::Folder { folder } = window(app).body else {
            panic!("the folder step");
        };
        folder.low_risk
    }

    /// What the review says of low-risk commands and of agents.
    pub fn review(app: &Core) -> Vec<(String, String)> {
        let SetupBody::Review { review } = window(app).body else {
            panic!("the review");
        };
        review
            .rows
            .iter()
            .filter(|row| row.label == "Low-risk commands" || row.label == "Agents can start them")
            .map(|row| (row.label.clone(), row.values[0].text.clone()))
            .collect()
    }

    pub fn pair(label: &str, value: &str) -> (String, String) {
        (label.to_owned(), value.to_owned())
    }

    /// A client's request's page, opened over a world with `approval` in force.
    pub fn request(
        approval: ApprovalSettings,
        kind: ClientRequestKind,
        decision: serde_json::Value,
    ) -> overcoil_app::core::DecisionPageView {
        let world = shared();
        {
            let mut held = world.borrow_mut();
            held.runtime.settings.approval = approval;
            held.requests = vec![pending_request(
                "req_01j8x3n1b3c5d7e9f1g3h5j7k4",
                kind,
                decision,
            )];
        }
        page_of(&refreshed(&world))
    }

    pub fn approval(world: &std::rc::Rc<std::cell::RefCell<World>>, settings: ApprovalSettings) {
        world.borrow_mut().runtime.settings.approval = settings;
    }
}

use helpers::*;

/// While no folder is registered the box only records the choice; turned off, the later steps
/// say what stays true, and Set up carries it in its one decision and writes no line itself.
#[test]
fn turning_the_choice_off_goes_with_set_up() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    let on = choice(&app).unwrap();
    assert!(on.checked);
    app.dispatch(on.toggle.clone()).unwrap();
    let off = choice(&app).unwrap();
    assert!(!off.checked);
    assert_eq!(
        (off.title, off.line, off.note),
        (on.title, on.line, on.note)
    );

    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::ClaudeCode,
    })
    .unwrap();
    let SetupBody::Connect { connect } = window(&app).body else {
        panic!("the connect step");
    };
    assert_eq!(connect.agent_runs.title, "Let agents run low-risk commands");
    assert!(
        connect
            .agent_runs
            .detail
            .contains("except ones that use your saved secrets or protected folders")
    );
    app.dispatch(Action::SetupForward).unwrap();
    let SetupBody::Permissions { permissions } = window(&app).body else {
        panic!("the permissions step");
    };
    assert_eq!(
        permissions.rows[0].detail,
        "Lets approved commands reach Documents, Desktop, Downloads and iCloud Drive. Commands \
         that need no approval never get it."
    );
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(
        review(&app),
        [
            pair(
                "Low-risk commands",
                "Ask before using secrets or protected folders"
            ),
            pair("Agents can start them", "Yes"),
        ]
    );

    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    assert!(world.borrow().setup_challenges[0].ask_for_access);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(world.borrow().setups[0].0.ask_for_access);
    assert!(
        !world
            .borrow()
            .settings_sets
            .iter()
            .any(|change| matches!(change, SettingChange::AskForAccess(_)))
    );
    while window(&app).page != SetupPage::Folder {
        app.dispatch(Action::SetupBack).unwrap();
    }
    assert!(!choice(&app).unwrap().checked, "the value now in force");
}

/// Left on, or turned back on, Set up's decision says nothing of it. With the value in force
/// asking already, turning it on is no part of the decision, which can only tighten: it waits on
/// its own page for Touch ID once Set up is done.
#[test]
fn the_default_is_not_recorded_and_a_looser_choice_waits_for_touch_id() {
    for (in_force, toggles, page) in [
        (ApprovalSettings::default(), 0, false),
        (ApprovalSettings::default(), 2, false),
        (ACCESS, 0, false),
        (ACCESS, 1, true),
    ] {
        let home = Home::new();
        let (world, mut app) = first_run(&home);
        approval(&world, in_force);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        assert_eq!(choice(&app).unwrap().checked, !in_force.access);
        for _ in 0..toggles {
            app.dispatch(Action::ToggleSetupLowRisk).unwrap();
        }
        while window(&app).page != SetupPage::Review {
            app.dispatch(Action::SetupForward).unwrap();
        }
        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        assert!(!world.borrow().setups[0].0.ask_for_access);
        assert_eq!(window(&app).page, SetupPage::Ready);
        assert_eq!(app.state().decision_window.is_some(), page, "{in_force:?}");
        assert_eq!(
            world
                .borrow()
                .settings_sets
                .contains(&SettingChange::AskForAccess(false)),
            page
        );
    }
}

/// Once a folder is registered the box shows the value in force and writes the settings file:
/// off applies at once, and on again opens the page that asks for Touch ID, leaving the box off
/// until the person allows it there. With every command needing approval there is no choice.
#[test]
fn once_a_folder_is_registered_the_box_changes_the_setting() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Folder);
    assert!(choice(&app).unwrap().checked);
    app.dispatch(Action::ToggleSetupLowRisk).unwrap();
    assert!(!choice(&app).unwrap().checked);
    assert_eq!(app.state().decision_window, None, "stricter asks nothing");

    app.dispatch(Action::ToggleSetupLowRisk).unwrap();
    assert!(!choice(&app).unwrap().checked, "the file only asks");
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::AskForAccess(true),
            SettingChange::AskForAccess(false)
        ]
    );
    assert!(matches!(
        page_of(&app).key,
        DecisionPage::Settings { page_id } if page_id == support::low_risk_page().page_id
    ));
    assert!(app.state().effects.contains(&Effect::RaiseWindow {
        window: AppWindow::Decisions
    }));

    {
        let mut held = world.borrow_mut();
        held.settings_pages.clear();
        held.runtime.settings.approval = ALWAYS;
    }
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(choice(&app), None);
    assert!(app.dispatch(Action::ToggleSetupLowRisk).is_err());
}

/// What a page says of the secrets a low-risk command uses: that it needs no asking, that every
/// one waits for approval while the person's one choice asks, and otherwise that it needs none
/// except where they chose.
#[test]
fn a_secrets_words_follow_the_approval_settings() {
    let import = json!({"file": "/Users/someone/secrets.yaml",
        "entries": [{"key": "slack.token", "slot": "slack_token"}]});
    let without = "Low-risk commands can use it without asking you.";
    let waits = "a command still needs your approval to use it.";
    let except =
        "Low-risk commands can use it without asking you, except where you chose to be asked.";
    let both = ApprovalSettings {
        always: true,
        ..ACCESS
    };
    for (settings, line, subtitle, footer) in [
        (
            ApprovalSettings::default(),
            without,
            "Low-risk commands can use one by its name without asking you.",
            "Low-risk commands that name it can use it right away.\nOthers wait for your approval.",
        ),
        (
            ACCESS,
            waits,
            "A command you approve can use one by its name.",
            "Commands that name it can use it once you approve them.",
        ),
        (
            both,
            waits,
            "A command you approve can use one by its name.",
            "Commands that name it can use it once you approve them.",
        ),
        (SECRET, except, EXCEPT_WINDOW, EXCEPT_FOOTER),
        (ALWAYS, except, EXCEPT_WINDOW, EXCEPT_FOOTER),
        (OTHER, except, EXCEPT_WINDOW, EXCEPT_FOOTER),
    ] {
        for (kind, decision) in [
            (ClientRequestKind::SecretImport, import.clone()),
            (ClientRequestKind::SecretAdd, json!({"slot": "slack_token"})),
        ] {
            let DecisionBody::Secrets { secrets } = request(settings, kind, decision).body else {
                panic!("a secrets page");
            };
            assert!(secrets.line.ends_with(line), "{}", secrets.line);
        }
        let world = crate::windows::helpers::world();
        approval(&world, settings);
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSecretsWindow))
            .unwrap();
        assert_eq!(
            app.state().secrets_window.clone().unwrap().subtitle,
            format!("Kept in your Keychain. {subtitle} Values are never shown.")
        );
        let world = shared();
        proposed(&world);
        naming_secret(&world, "slack_token");
        approval(&world, settings);
        let page = page_of(&refreshed(&world));
        assert!(matches!(page.key, DecisionPage::Secret { .. }));
        assert_eq!(page.footer, footer);
    }
}

/// A folder's page says low-risk commands run without asking, except where the person chose to
/// be asked while any stricter value is in force; the welcome's steps change only while every
/// command needs approval.
#[test]
fn a_folder_and_the_welcome_say_which_commands_ask() {
    for (settings, chosen) in [
        (ApprovalSettings::default(), false),
        (ACCESS, true),
        (SECRET, true),
        (OTHER, true),
        (ALWAYS, true),
    ] {
        let page = request(
            settings,
            ClientRequestKind::RegisterRoot,
            json!({"name": "scripts", "path": "/Users/someone/scripts", "create": false}),
        );
        assert_eq!(page.footer, "Adds this folder only.");
        let DecisionBody::Request { request } = page.body else {
            panic!("a folder's page");
        };
        let line: String = request
            .line
            .unwrap()
            .iter()
            .map(|part| match part {
                overcoil_app::core::StatusPart::Words { text, .. } => text.clone(),
                other => panic!("words: {other:?}"),
            })
            .collect();
        assert_eq!(
            line,
            if chosen {
                "Overcoil reads command files from it. Low-risk commands in it run without asking \
                 you, except where you chose to be asked, and high-risk ones wait for your \
                 approval."
            } else {
                "Overcoil reads command files from it. Low-risk commands in it run without asking \
                 you, and high-risk ones wait for your approval."
            }
        );

        let home = Home::new();
        let (world, mut app) = first_run(&home);
        approval(&world, settings);
        app.dispatch(Action::Refresh).unwrap();
        let SetupBody::Welcome { welcome } = window(&app).body else {
            panic!("the welcome");
        };
        assert_eq!(
            welcome.steps[1].text,
            if settings.always {
                "Ask your agent to save it as a command, and approve it with Touch ID."
            } else {
                "Ask your agent to save it as a command. Low-risk ones run right away, and \
                 high-risk ones wait for your Touch ID."
            }
        );
        assert_eq!(
            welcome.line,
            "Overcoil runs the commands your agent writes, right here on your Mac. You stay in \
             control: high-risk ones never run without your approval, and you see every run."
        );
    }
}

/// The agents' switch says which low-risk commands it leaves out: the ones that use a secret or
/// a protected folder while the person's one choice asks, and where they chose to be asked while
/// any other value does, in the Connections window, on an agent's Connect page and in setup.
#[test]
fn the_switch_says_which_commands_it_leaves_out() {
    let access = "except ones that use your saved secrets or protected folders.";
    let chosen = "except where you chose to be asked.";
    for (settings, which) in [
        (
            ApprovalSettings::default(),
            "including ones that use your saved secrets or protected folders.",
        ),
        (ACCESS, access),
        (SECRET, chosen),
        (OTHER, chosen),
        (ALWAYS, chosen),
        (
            ApprovalSettings {
                other: true,
                ..ACCESS
            },
            chosen,
        ),
        (
            ApprovalSettings {
                secret: true,
                ..ACCESS
            },
            access,
        ),
    ] {
        let support = Support::new();
        let (world, mut app) = opened(&support);
        approval(&world, settings);
        app.dispatch(Action::Refresh).unwrap();
        assert_eq!(
            row(&app, "Codex").agent_runs.unwrap().detail,
            format!(
                "Lets Codex run your low-risk commands without asking you, {which} They run \
                 outside its own sandbox."
            )
        );

        let world = shared();
        approval(&world, settings);
        world.borrow_mut().pending_enrollments =
            vec![crate::agents::helpers::request_elsewhere("codex")];
        let DecisionBody::Connect { connect } = page_of(&refreshed(&world)).body else {
            panic!("a Connect page");
        };
        let detail = connect.agent_runs.unwrap().detail;
        assert!(
            detail.ends_with(&format!(
                "without asking you, {which} They run outside its own sandbox."
            )),
            "{detail}"
        );

        let home = Home::new();
        let (world, mut app) = at_page(&home, SetupPage::Connect);
        approval(&world, settings);
        app.dispatch(Action::Refresh).unwrap();
        let SetupBody::Connect { connect } = window(&app).body else {
            panic!("the connect step");
        };
        assert_eq!(
            connect.agent_runs.detail,
            format!(
                "Lets Claude Code and Codex run your low-risk commands without asking you, \
                 {which} They run outside the agent\u{2019}s own sandbox."
            )
        );
    }
}

/// The switch under each agent host not connected: on, naming its agent, one for each. Turned
/// off, the press grants nothing and the other host's stays on; it can't be turned while its
/// press is under way.
#[test]
fn each_agent_not_connected_has_its_own_switch() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    let codex = row(&app, "Codex").agent_runs.unwrap();
    assert!(codex.on && codex.enabled);
    assert_eq!(codex.title, "Let Codex run low-risk commands");
    assert_eq!(
        codex.detail,
        "Lets Codex run your low-risk commands without asking you, including ones that use your \
         saved secrets or protected folders. They run outside its own sandbox."
    );
    assert_eq!(
        row(&app, "Claude Code").agent_runs.unwrap().title,
        "Let Claude Code run low-risk commands"
    );
    assert_eq!(row(&app, "Raycast").agent_runs, None);

    app.dispatch(codex.toggle).unwrap();
    assert!(!row(&app, "Codex").agent_runs.unwrap().on);
    assert!(row(&app, "Claude Code").agent_runs.unwrap().on);
    press(&mut app, "Codex");
    let under_way = row(&app, "Codex").agent_runs.unwrap();
    assert!(!under_way.on && !under_way.enabled);
    assert!(app.dispatch(under_way.toggle).is_err());
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        sent(&world).as_slice(),
        [(Decision::EnrollClient(enroll), true)] if enroll.grants.is_empty()
    ));
    let connected = row(&app, "Codex");
    assert_eq!(connected.agent_runs, None);
    assert_eq!(connected.grants[0].label, "Runs only commands you approved");
}

/// With the settings file asking no Touch ID to connect, a press whose switch is on still asks,
/// carries the mark and has the window's note say connecting asks; with every switch off none of
/// it does, and the press connects at once.
#[test]
fn the_grant_asks_for_touch_id_whatever_connecting_asks() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    world.borrow_mut().runtime.settings.presence = PresenceSettings {
        asks_for: Vec::new(),
        allow_password: true,
    };
    app.dispatch(Action::Refresh).unwrap();
    let note = |app: &Core| {
        app.state()
            .connections_window
            .clone()
            .unwrap()
            .note
            .unwrap()
    };
    assert_eq!(
        note(&app),
        "Connecting and allowing ask for Touch ID.\nDisconnecting and withdrawing don\u{2019}t."
    );
    assert!(row(&app, "Codex").button.unwrap().touch_id);
    let configured = |host| Action::AgentConfigured {
        host,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/config".to_owned(),
        },
    };
    press(&mut app, "Codex");
    app.dispatch(configured(AgentHost::Codex)).unwrap();
    assert!(sent(&world).is_empty(), "nothing goes before presence");
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        sent(&world).as_slice(),
        [(Decision::EnrollClient(enroll), true)]
            if enroll.grants == [Capability::RunsWithoutApproval]
    ));

    let claude = row(&app, "Claude Code").agent_runs.unwrap();
    app.dispatch(claude.toggle).unwrap();
    assert_eq!(
        note(&app),
        "Allowing asks for Touch ID.\nConnecting, disconnecting and withdrawing don\u{2019}t."
    );
    assert!(!row(&app, "Claude Code").button.unwrap().touch_id);
    press(&mut app, "Claude Code");
    app.dispatch(configured(AgentHost::ClaudeCode)).unwrap();
    assert!(matches!(
        sent(&world).last(),
        Some((Decision::EnrollClient(enroll), false)) if enroll.grants.is_empty()
    ));
}

/// A secret or a schedule a high-risk command gains is never why it needs approval, since it
/// needed it before, and a secret is no reason for a low-risk one unless the person asked. A
/// schedule or a button is one only while another stricter value asks, and nothing is while every
/// command needed approval already.
#[test]
fn a_change_names_only_what_makes_it_need_approval() {
    let secret = "env:\n  TOKEN: {secret: slack_token}\n";
    let schedule = "schedule:\n  - timing: {kind: weekly, days: [monday], times: [\"09:00\"], time_zone: Europe/Belgrade}\n";
    let button = "buttons: [raycast]\n";
    for (added, high, settings, expected) in [
        (secret, false, ApprovalSettings::default(), None),
        (
            secret,
            false,
            ACCESS,
            Some("It now reads a secret, so it needs your Touch ID."),
        ),
        (secret, true, ACCESS, None),
        (schedule, true, OTHER, None),
        (button, true, OTHER, None),
        (schedule, false, ApprovalSettings::default(), None),
        (schedule, false, ACCESS, None),
        (
            schedule,
            false,
            OTHER,
            Some("It now has a schedule, so it needs your Touch ID."),
        ),
        (button, false, ApprovalSettings::default(), None),
        (
            button,
            false,
            OTHER,
            Some("It\u{2019}s now on a button, so it needs your Touch ID."),
        ),
        (secret, false, ALWAYS, None),
        (schedule, false, ALWAYS, None),
    ] {
        let world = crate::presence_text::helpers::changed(added);
        approval(&world, settings);
        if high {
            for source in world.borrow_mut().sources.values_mut() {
                source.content = source.content.replace("risk: low", "risk: high");
                assert!(source.content.contains("risk: high"));
            }
        }
        let DecisionBody::Changed { changed } = page_of(&refreshed(&world)).body else {
            panic!("a changed page");
        };
        assert_eq!(changed.attention.as_deref(), expected, "{added} {high}");
    }
}

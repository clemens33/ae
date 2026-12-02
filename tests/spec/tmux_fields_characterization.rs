mod tmux_fields_characterization {
    use super::super::{
        FleetListingRow, FleetPane, FleetSession, LookOptions, MenuClient, MotionPane,
        ObservedClient, ObservedPane, ObservedPaneProbe, ObservedViewer, OptionReading,
        PickerSession, ServerPanes, SessionPanes, WatchPane, WindowActivity, WindowPane,
        interpret_all_panes, interpret_clients, interpret_fleet_listing, interpret_fleet_panes,
        interpret_fleet_sessions, interpret_menu_client, interpret_motion_panes,
        interpret_pane_probe, interpret_panes, interpret_picker_sessions, interpret_viewer,
        interpret_watch_panes, interpret_window_panes,
    };
    use crate::harness_state::HarnessState;

    #[test]
    fn pane_enumeration_keeps_one_blank_pane_for_each_malformed_row() {
        let blank = ObservedPane {
            pane_id: None,
            pid: None,
            dead: None,
            slot: None,
            command: None,
            observed: HarnessState::Unknown,
        };
        let live = ObservedPane {
            dead: Some(false),
            slot: Some("ma\tin".into()),
            command: Some("codex".into()),
            observed: HarnessState::Busy,
            ..blank.clone()
        };
        let output =
            "0 | ma\tin | busy | codex\r\r\n1 | lead | idle\n0 | lead | extra | idle | zsh\n\n";
        assert_eq!(
            interpret_panes(true, output),
            Ok(vec![live, blank.clone(), blank.clone(), blank])
        );
        assert_eq!(interpret_panes(true, ""), Ok(vec![]));
        assert!(interpret_panes(false, output).is_err());
    }

    #[test]
    fn all_panes_drops_malformed_rows_before_attributing_them() {
        let whole = "alpha | feat\ture | 1 | lead | idle | codex | %4 | 19\r\r\n";
        let session = SessionPanes {
            branch: Some("feat\ture".into()),
            panes: vec![ObservedPane {
                pane_id: Some("%4".into()),
                pid: Some(19),
                dead: Some(true),
                slot: Some("lead".into()),
                command: Some("codex".into()),
                observed: HarnessState::Idle,
            }],
        };
        for bad in [
            "",
            "\n",
            "alpha | feature | 1 | lead | idle | codex | %4\n",
            "alpha | feature | 1 | lead | idle | codex | %4 | 19 | extra\n",
            "alpha | feature | 1 | lead | idle | co | dex | %4 | 19\n",
            " | feature | 1 | lead | idle | codex | %4 | 19\n",
        ] {
            assert_eq!(
                interpret_all_panes(true, bad),
                Ok(ServerPanes::default()),
                "{bad:?}"
            );
            let panes = interpret_all_panes(true, &format!("{bad}{whole}")).unwrap();
            assert_eq!(panes.session("alpha"), Some(&session), "{bad:?}");
        }
        assert!(interpret_all_panes(false, whole).is_err());
    }

    #[test]
    fn viewer_requires_one_row_and_keeps_the_whole_socket_path() {
        let viewer = |path: &str| ObservedViewer {
            slot: Some("main".into()),
            session: Some("alpha".into()),
            agent: Some("cx:lead".into()),
            session_uuid: OptionReading::Set("seat-uuid".into()),
            socket_path: Some(path.into()),
        };
        for path in ["/tmp/ae", "/tmp/ae | worker | socket", "/tmp/ae\tpeer\r"] {
            let output = format!("main | alpha | cx:lead | seat-uuid | {path}\n");
            assert_eq!(interpret_viewer(true, &output), Some(viewer(path)));
            assert_eq!(interpret_viewer(false, &output), None);
            assert_eq!(interpret_viewer(true, &format!("{output}\n")), None);
        }
        for bad in ["", "\n", "main | alpha | cx:lead | seat-uuid\n"] {
            assert_eq!(interpret_viewer(true, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn watchdog_panes_keep_command_tails_and_refuse_an_incomplete_snapshot() {
        for command in [
            "claude",
            "wrapper | child | leaf",
            "wrapper\tchild",
            "claude\r",
        ] {
            let output = format!("%3 | main | cl:lead | 42 | idle | 1:1764000000 | {command}\r\n");
            assert_eq!(
                interpret_watch_panes(true, &output),
                Some(vec![WatchPane {
                    pane_id: "%3".into(),
                    slot: Some("main".into()),
                    agent: Some("cl:lead".into()),
                    current_command: command.into(),
                    pane_pid: Some(42),
                    observed: "idle".into(),
                    window: Some(WindowActivity {
                        panes: 1,
                        at: 1_764_000_000,
                    }),
                }])
            );
            assert_eq!(interpret_watch_panes(false, &output), None);
            for bad in [
                "\n",
                "%3 | main | cl:lead | 42 | idle\n",
                "%3 | main | cl:lead | 42 | idle | 1:1764000000\n",
            ] {
                assert_eq!(interpret_watch_panes(true, bad), None, "{bad:?}");
                assert_eq!(interpret_watch_panes(true, &format!("{output}{bad}")), None);
            }
        }
        assert_eq!(interpret_watch_panes(true, ""), Some(vec![]));
    }

    #[test]
    fn motion_panes_refuse_a_snapshot_with_any_malformed_row() {
        let whole = "%4 | cl|lä\tad | 2\r\r\n";
        assert_eq!(
            interpret_motion_panes(true, whole),
            Some(vec![MotionPane {
                pane_id: "%4".into(),
                agent: Some("cl|lä\tad".into()),
                session_attached: 2,
            }])
        );
        for bad in [
            "\n",
            "%4 | cl:lead\n",
            "%4 | cl:lead | 2 | extra\n",
            "%4 | cl:lead | 2\t\n",
        ] {
            assert_eq!(interpret_motion_panes(true, bad), None, "{bad:?}");
            assert_eq!(interpret_motion_panes(true, &format!("{whole}{bad}")), None);
        }
        assert_eq!(interpret_motion_panes(true, ""), Some(vec![]));
        assert_eq!(interpret_motion_panes(false, whole), None);
    }

    #[test]
    fn window_panes_drop_short_rows_and_keep_the_agent_tail() {
        let prefix = "%5 | @4 | look-stamp | path\tname | console-uuid | 1 | 2 | 3";
        let short = "%5 | @4 | look-stamp | path | console-uuid | 1 | 2\n";
        let bad_index = "%5 | @4 | look-stamp | path | console-uuid | 1 | two | 3 | cx:lead\n";
        for agent in ["cx:lä", "cx:lead | peer | observer"] {
            let output = format!("{short}{bad_index}\n{prefix} | {agent}\t\n");
            assert_eq!(
                interpret_window_panes(true, &output),
                Some(vec![WindowPane {
                    pane_id: "%5".into(),
                    window_id: "@4".into(),
                    theme: "look-stamp".into(),
                    reader_src: Some("path\tname".into()),
                    console: Some("console-uuid".into()),
                    dead: true,
                    window_index: 2,
                    pane_index: 3,
                    agent: Some(agent.into()),
                }])
            );
            assert_eq!(interpret_window_panes(false, &output), None);
        }
        for empty in ["", "\n", short, bad_index] {
            assert_eq!(interpret_window_panes(true, empty), Some(vec![]));
        }
    }

    #[test]
    fn pane_probe_uses_the_first_line_and_keeps_the_command_tail() {
        for command in [
            "codex",
            "wrapper | child | leaf",
            "wrapper\tchild",
            "codex\r",
        ] {
            let output = format!("42 | {command}\r\n23 | ignored\n");
            assert_eq!(
                interpret_pane_probe(true, &output),
                Some(ObservedPaneProbe {
                    pid: Some(42),
                    command: command.into(),
                })
            );
            assert_eq!(interpret_pane_probe(false, &output), None);
        }
        for bad in ["", "\n42 | codex\n", "42\n"] {
            assert_eq!(interpret_pane_probe(true, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn attached_client_rows_drop_wrong_arity_but_keep_unreadable_activity() {
        let good = ObservedClient {
            name: "/dev/ttys001".into(),
            session: "alpha".into(),
            pane: "%4".into(),
            activity: Some(42),
        };
        let unknown = ObservedClient {
            name: "/dev/ttys002".into(),
            activity: None,
            ..good.clone()
        };
        let trailing_cr = ObservedClient {
            name: "/dev/ttys003".into(),
            ..unknown.clone()
        };
        let empty_activity = ObservedClient {
            name: "/dev/ttys004".into(),
            ..unknown.clone()
        };
        let output = concat!(
            "/dev/ttys001 | alpha | %4 | 42\n",
            "/dev/ttys001 | alpha | %4\n",
            "/dev/ttys001 | alpha | %4 | 42 | extra\n",
            "\n",
            "/dev/ttys002 | alpha | %4 | 4\t2\n",
            "/dev/ttys003 | alpha | %4 | 42\r\r\n",
            "/dev/ttys004 | alpha | %4 | \n",
        );
        assert_eq!(
            interpret_clients(true, output),
            Some(vec![good, unknown, trailing_cr, empty_activity])
        );
        assert_eq!(interpret_clients(true, ""), Some(vec![]));
        assert_eq!(interpret_clients(false, output), None);
    }

    #[test]
    fn fleet_panes_drop_short_rows_and_keep_the_agent_tail() {
        let prefix = "alpha | %4 | ";
        let short = "alpha | %4\n";
        let view = "_aeview-1-2 | %4 | cx:lead\n";
        for agent in ["", "cx:lead", "cx:lead | peer | observer", "cx:le\tad"] {
            let output = format!("{short}{view}\n{prefix}{agent}\r\r\n");
            assert_eq!(
                interpret_fleet_panes(true, &output),
                Some(vec![FleetPane {
                    session: "alpha".into(),
                    pane: "%4".into(),
                    agent: agent.into(),
                }])
            );
            assert_eq!(interpret_fleet_panes(false, &output), None);
        }
        for empty in ["", "\n", short, view] {
            assert_eq!(interpret_fleet_panes(true, empty), Some(vec![]));
        }
    }

    #[test]
    fn fleet_strip_requires_a_whole_ranked_session_row() {
        let good = FleetSession {
            name: "alpha".into(),
            id: "$3".into(),
            rank: "2".into(),
        };
        let output = concat!(
            "alpha | $3 | \t2\r\n",
            "alpha | $3\n",
            "alpha | $3 | 2 | extra\n",
            "alpha | $3 | 2\t0\n",
            "\n",
        );
        assert_eq!(interpret_fleet_sessions(true, output), Some(vec![good]));
        assert_eq!(interpret_fleet_sessions(true, ""), Some(vec![]));
        assert_eq!(interpret_fleet_sessions(false, output), None);
    }

    #[test]
    fn watchdog_fleet_listing_drops_a_shifted_row_and_keeps_a_vacant_rank() {
        let ranked = FleetListingRow {
            name: "alpha".into(),
            id: "$3".into(),
            rank: Some("2".into()),
            look: LookOptions {
                icons: "on".into(),
                palette: "fe\tat|blue".into(),
                drawn: "ascii".into(),
                motion: "off".into(),
            },
        };
        let vacant = FleetListingRow {
            name: "beta".into(),
            id: "$4".into(),
            rank: None,
            ..ranked.clone()
        };
        let output = concat!(
            "alpha | $3 | 2 | on | fe\tat|blue | ascii | off\r\n",
            "alpha | $3 | 2 | on | feat | ascii\n",
            "alpha | $3 | 2 | on | feat | ascii | off | extra\n",
            "alpha | $3 | 2 | on | fe | at | ascii | off\n",
            "\n",
            "beta | $4 |  | on | fe\tat|blue | ascii | off\n",
        );
        assert_eq!(
            interpret_fleet_listing(true, output),
            Some(vec![ranked, vacant])
        );
        assert_eq!(interpret_fleet_listing(true, ""), Some(vec![]));
        assert_eq!(interpret_fleet_listing(false, output), None);
    }

    #[test]
    fn menu_client_ignores_malformed_rows_but_refuses_duplicate_whole_rows() {
        let client = "/tmp/client\ttty";
        let whole = "/tmp/client\ttty | 124 | $3 | alpha | 27 | 90\n";
        let good = MenuClient {
            pid: "124".into(),
            session_id: "$3".into(),
            session_name: "alpha".into(),
            height: 27,
            width: 90,
        };
        for bad in [
            "",
            "\n",
            "/tmp/client\ttty | 124 | $3 | alpha | 27\n",
            "/tmp/client\ttty | 124 | $3 | alpha | 27 | 90 | extra\n",
            "/tmp/client\ttty | 124 | $3 | alpha | 27 | 90\r\r\n",
            "/tmp/client\ttty | 124 | $3 | al\tpha | 27 | 90\n",
            "/tmp/other | 124 | $3 | alpha | 27 | 90\n",
        ] {
            assert_eq!(interpret_menu_client(true, bad, client), None, "{bad:?}");
            assert_eq!(
                interpret_menu_client(true, &format!("{bad}{whole}"), client),
                Some(good.clone())
            );
        }
        assert_eq!(interpret_menu_client(true, &whole.repeat(2), client), None);
        assert_eq!(interpret_menu_client(false, whole, client), None);
    }

    #[test]
    fn picker_preserves_short_legacy_and_current_rows_without_losing_goal_pipes() {
        let partial = PickerSession {
            name: "alpha".into(),
            id: "$3".into(),
            rank: 2,
            glyph: String::new(),
            main_pane: String::new(),
            branch: String::new(),
            agents: String::new(),
            activity: None,
            created_at: None,
            goal: String::new(),
        };
        let legacy = PickerSession {
            glyph: "A".into(),
            main_pane: "%4".into(),
            branch: "main".into(),
            agents: "v1".into(),
            goal: "investigate | retry\tstep".into(),
            ..partial.clone()
        };
        let current = PickerSession {
            activity: Some(42),
            created_at: Some(23),
            goal: "build | test | ship".into(),
            ..legacy.clone()
        };
        let empty_times = PickerSession {
            goal: "ship".into(),
            ..legacy.clone()
        };
        let empty_goal = PickerSession {
            goal: String::new(),
            ..current.clone()
        };
        let malformed_times = PickerSession {
            goal: "4\t2 | 23 | ship".into(),
            ..legacy.clone()
        };
        let output = concat!(
            "alpha | $3\n",
            "alpha | $3 | 2\n",
            "\n",
            "alpha | $3 | 2 | A | %4 | main | v1 | investigate | retry\tstep\n",
            "alpha | $3 | 2 | A | %4 | main | v1 | 42 | 23 | build | test | ship\n",
            "alpha | $3 | 2 | A | %4 | main | v1 | 42 | 23 | \n",
            "alpha | $3 | 2 | A | %4 | main | v1 |  |  | ship\n",
            "alpha | $3 | 2 | A | %4 | main | v1 | 0 | 9223372036854775808 | ship\n",
            "alpha | $3 | 2 | A | %4 | main | v1 | 4\t2 | 23 | ship\n",
        );
        assert_eq!(
            interpret_picker_sessions(true, output),
            Some(vec![
                partial,
                legacy,
                current,
                empty_goal,
                empty_times.clone(),
                empty_times,
                malformed_times
            ])
        );
        assert_eq!(interpret_picker_sessions(true, ""), Some(vec![]));
        assert_eq!(interpret_picker_sessions(false, output), None);
    }
}

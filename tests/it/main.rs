//! The single integration-test target (`[[test]] name = "it"`).
//!
//! One target, `mod` submodules. Cargo would otherwise build and link one test
//! binary per `tests/*.rs`, and shared helpers would have no home that is not
//! also a test target.

mod acctrefuse_spec;
mod aeinstance_p1_spec;
mod anywin_spec;
mod apistall_spec;
mod app_cli_spec;
mod app_clip_spec;
mod app_composer_spec;
mod app_copy_spec;
mod app_family_spec;
mod app_live;
mod app_loop_pin_spec;
mod app_menu_activity_memos_spec;
mod app_menu_end_spec;
mod app_mode;
mod app_mouse_spec;
mod app_open_hook_spec;
mod app_open_live_spec;
mod app_open_pure_spec;
mod app_orchhead_spec;
mod app_peek_spec;
mod app_resize_spec;
mod app_restart_busy;
mod app_select_spec;
mod app_selected_spec;
mod app_settings_spec;
mod app_side_spec;
mod app_snappy_spec;
mod app_spec;
mod app_tail_spec;
mod app_upgrade_spec;
mod app_ux_spec;
mod app_view_file_spec;
mod app_view_spec;
mod app_wheel_spec;
mod app_writer_spec;
mod appfanout_spec;
mod appsingle_live_spec;
mod appsingle_spec;
mod apptext_spec;
mod archive;
mod archive_from;
mod archive_harness_spec;
mod archive_publish;
mod archive_purge;
mod autochoice_spec;
mod autocompact_roster_spec;
mod autoreseat;
#[allow(
    clippy::expect_used,
    reason = "the frozen trustcompact addendum uses expect in a helper and its bytes stay as frozen"
)]
mod autotrust_spec;
mod banked_runtime_spec;
mod banked_spec;
mod bdoctor_spec;
mod bgmark_doctrine_spec;
mod bgmark_spec;
mod board;
mod board_stream_spec;
mod boxalert_spec;
mod brief;
mod brief_retry;
mod callerident;
mod calver;
mod capture;
mod catalog_gen_spec;
mod chat_first_spec;
mod chat_look_spec;
mod chat_midturn_spec;
mod chat_needs_you_spec;
mod chat_polish_spec;
mod chat_quiet_spec;
mod chat_window0_spec;
mod chat_wrap_pins;
mod chat_wrap_spec;
mod cli;
mod clientfollow_cover_spec;
mod clientfollow_reattach_supplement;
mod clientfollow_resume_spec;
mod clientfollow_snapshot_supplement;
mod cliparse_flag_extra_spec;
mod cliparse_spec;
mod codexfake;
mod compact;
mod composer_spec;
mod console;
mod console_input_spec;
mod console_p35_spec;
mod console_p36_spec;
mod console_p3_spec;
mod console_replies_spec;
mod copilot_spec;
mod credits_doctrine_spec;
mod ctxpush_spec;
mod daemons;
mod deadtool;
mod dechist_spec;
mod declared_task_spec;
mod deliver;
mod desk_check_routes;
mod desk_check_spec;
mod desk_display_spec;
#[allow(
    clippy::similar_names,
    reason = "the frozen spec binds `seat` and `set` in one test and its bytes stay as board-rev froze them"
)]
mod desk_helper_spec;
mod desk_record_edges_spec;
mod desk_record_spec;
mod desk_status_pending_spec;
mod desk_status_spec;
#[allow(
    clippy::similar_names,
    reason = "the frozen spec binds `seat` and `set` in one test and its bytes stay as deskbl-spec froze them"
)]
mod deskbl_route_spec;
mod deskbl_spec;
mod dialogseat_live_spec;
mod dialogseat_spec;
mod docclaims_spec;
mod doctor;
mod doctor_feeds_spec;
mod doors;
mod draftclaim_spec;
mod dupconv_spec;
mod effort_floor_doctor_spec;
mod effort_live_spec;
mod effort_record_v2_spec;
mod effort_resume_spec;
mod effort_retire_spec;
mod effort_spec;
mod enter_shim;
mod entry;
mod entry_app_spec;
mod entry_first_use_spec;
mod entry_name_app_spec;
mod errsign_spec;
mod features_api_spec;
mod features_spec;
mod firsthour_spec;
mod fixtures;
mod fleet_read_spec;
mod fleet_run_spec;
mod fleetstore_fifo_spec;
mod floor;
mod freebox_spec;
mod freeteam_spec;
mod gate;
mod gateread_spec;
mod gcmerge_spec;
mod gcspeed_spec;
mod git;
mod glmvariant_spec;
mod glmvariant_supplement_spec;
mod goquota_spec;
mod harness_smoke;
mod heldwords_spec;
mod holdmany_spec;
mod honeststatus_spec;
mod honestwords_spec;
mod hunt1_spec;
#[allow(
    clippy::expect_used,
    reason = "the frozen spec uses expect in its fixtures and its bytes stay as nav froze them"
)]
mod hy_policy_spec;
mod idlerestart_spec;
mod imgpaste_spec;
mod inboxseat_spec;
mod init;
mod install;
mod keepconv_spec;
mod lanemd_chat_spec;
mod launch_context_spec;
#[allow(
    clippy::fn_params_excessive_bools,
    reason = "frozen #309 acceptance spec, lint-only"
)]
mod leadfloor_spec;
#[allow(clippy::pedantic, reason = "frozen leadsolo acceptance spec")]
mod leadsolo_spec;
#[allow(clippy::pedantic, reason = "frozen licences191 acceptance spec")]
mod licenses_spec;
mod lifecycle;
mod lifefeed_bound_spec;
mod lifefeed_spec;
mod linkfeat_spec;
mod list_ended_spec;
mod list_harness_spec;
mod liveseats_spec;
mod login_expiry_race;
#[allow(
    clippy::too_many_lines,
    reason = "the frozen login expiry acceptance keeps its long scenarios as its author wrote them"
)]
mod login_expiry_spec;
mod loginstart_spec;
mod menu;
mod migrate;
mod modelpersist_spec;
mod monitor;
mod moveback_spec;
mod nativeview_alias;
mod needsorcha_spec;
mod needsorchb_spec;
mod needsorchc_spec;
mod o2guard_p2_spec;
mod o2guard_spec;
mod o4jump_pure_spec;
mod o4jump_spec;
mod o6ctx_spec;
mod o6life_s1a_run_spec;
mod o6life_s1a_spec;
mod o6list_live_spec;
mod o6list_spec;
mod o8snap_spec;
mod obsreask_spec;
mod oc2b_spec;
mod ocwarn_env_supplement;
mod ocwarn_io_spec;
mod ocwarn_mutation_spec;
mod ocwarn_spec;
mod onecard_spec;
mod orch_s1a_driver;
mod orch_s1a_spec;
mod orch_s3a_driver;
mod orchexec_charter_spec;
mod orchexec_delivery_spec;
mod orchrename_charter_spec;
mod orchrename_driver;
mod orchrename_end_spec;
mod orchrename_endfix_spec;
mod orchrename_rename_spec;
mod owed_spec;
#[allow(
    clippy::format_push_string,
    clippy::redundant_closure_for_method_calls,
    reason = "the frozen spec keeps the bytes ownerpack-rev froze: three pedantic findings that rust-lint raised at lines 96, 226 and 576"
)]
mod ownerpack_spec;
mod pairguard_after;
mod pairguard_spec;
mod pairpin_relaunch_spec;
mod pairpin_reseat_guard_spec;
mod pairpin_return_spec;
mod parity;
mod peerrestart_spec;
mod phase2;
mod phase3;
mod phonerecover_seat_spec;
mod pick_spec;
mod pipequiet_spec;
mod presetreseat_spec;
mod presetspawn_pins_spec;
mod presetspawn_spec;
mod profadmit_against_spec;
mod profadmit_pair_spec;
mod profadmit_quota_spec;
mod profadmit_spec;
mod profpic_driver;
#[allow(
    clippy::needless_raw_string_hashes,
    reason = "the frozen spec's bytes stay as profpic-spec froze them"
)]
mod profpic_spec;
mod profsrc_p2a_driver;
mod profsrc_p2a_spec;
mod profview_spec;
mod progress_spec;
mod provenance_spec;
mod quota;
mod quota_agy_spec;
mod quota_feed_spec;
mod quota_grok_spec;
mod quota_history_spec;
mod quota_muse_spec;
mod quota_pace_history_spec;
mod quota_view_spec;
mod reader;
#[path = "../../src/main.rs"]
mod real_main;
mod recovery_ladder_spec;
mod redact_spec;
mod refusal_rig;
mod regsid_spec;
mod relay_chat_spec;
mod relay_origin_spec;
mod relay_status_spec;
#[allow(
    clippy::manual_let_else,
    reason = "the frozen relaycap spec matches Timestamp::parse and its bytes stay as frozen"
)]
mod relaycap_spec;
mod relayquiet_spec;
mod relaywake_spec;
mod relaywake_unknown_driver;
mod renametell_notice_spec;
mod renametell_routing_spec;
mod renres_spec;
mod reqfilter_spec;
mod reqtext_spec;
mod reseat;
mod reseat_carry;
mod reseat_cover_spec;
mod reseat_headroom_spec;
mod reseatround_spec;
mod restartlock_spec;
mod restore;
mod restore_spec;
mod retiredeliv_spec;
mod run;
mod runwith_spec;
mod safeend_spec;
mod sanitize;
mod scratch;
mod seat_relaunch;
mod seatproof_spec;
mod seenstate_spec;
mod session_launch;
mod setups_spec;
mod shape;
mod shorthelper;
#[allow(
    clippy::large_types_passed_by_value,
    reason = "the frozen spec passes its frame by value and its bytes stay as nav froze them"
)]
mod sidecompact_spec;
mod sidesplit_spec;
mod slim_watch_spec;
mod solodrop_spec;
mod spawn;
mod staleack_spec;
mod stalebrief_spec;
mod staleheadroom_spec;
mod stats_store_s1_spec;
mod stats_store_s1_supplement;
mod stockclaude_spec;
mod support;
mod support_spec;
mod teamst2_spec;
mod teamst3_spec;
mod teamst4_spec;
mod teamst5a_spec;
mod teamst5b_spec;
mod teardown;
mod telegram;
mod tmuxlock_more;
mod tmuxlock_spec;
mod toolversion_spec;
mod transport;
mod trustcompact_frames;
#[allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "the frozen spec's bytes stay as trustcompact-spec froze them"
)]
mod trustcompact_spec;
mod trustmiss_spec;
mod trustwrap_spec;
mod typed;
mod upgcut_spec;
mod usage;
mod vendorblock_spec;
mod vendorwait_spec;
mod versionstamp_spec;
mod waithold_spec;
mod waiton_moved_spec;
mod waiton_spec;
mod warm;
mod watchdog_glue;
mod watchdog_spacing_spec;
mod watchdog_step;
mod watchdog_step_spec;
mod web_assets_spec;
mod web_auth_spec;
mod web_claim_spec;
mod web_desktop_text_spec;
mod web_http_spec;
mod web_licenses_spec;
mod web_lifecycle_spec;
mod web_link_guard_spec;
mod web_response_spec;
mod web_run;
#[allow(
    clippy::needless_raw_string_hashes,
    reason = "the frozen spec's bytes stay as nav froze them"
)]
mod web_server_spec;
#[allow(
    clippy::redundant_closure_for_method_calls,
    reason = "the frozen spec's bytes stay as nav froze them"
)]
mod web_topic_grammar_spec;
mod web_topic_tabs_edges;
mod web_topic_tabs_wire_spec;
mod web_topic_text_spec;
mod web_topic_wire_spec;
mod web_topics_archive_spec;
mod weeklyroom_spec;
mod worker_birth_decode_spec;
mod worker_birth_folds_spec;
mod worker_birth_retention_spec;
mod worker_birth_unproved_spec;
mod workerdone_spec;
mod wtgc_driver;
mod wtgc_spec;
mod wttrust_spec;
mod zwjbox_spec;

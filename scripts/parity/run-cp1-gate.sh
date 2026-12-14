#!/usr/bin/env bash
set -euo pipefail

tests=(
  "gateway_server::tests::v4_local_chat_round_trip"
  "gateway_server::heartbeat::tests::"
  "gateway_server::system_info::tests::"
  "gateway::local_chat::tests::"
  "gateway::local_chat::tasks::tests::"
  "gateway::local_chat::goals::tests::"
  "gateway::session_pins::tests::"
  "gateway::session_card::tests::"
  "gateway::local_chat::companion::tests::"
  "gateway::tool_usage::tests::"
  "gateway::local_chat::audit::tests::"
  "gateway::catalog_reads::tests::"
  "gateway::local_profiles::avatar::tests::"
  "gateway::speech_personas::tests::"
  "gateway_server::tests::local_activity_requires_v4_and_the_assigned_policy"
  "gateway::local_profiles::themes::tests::"
  "gateway::local_profiles::tests::"
  "gateway::presence::tests::"
  "gateway::tests::dispatcher_skills_methods_report_status_update_and_install"
  "gateway_server::tests::v4_negotiate_authorize_dispatch_and_call_cli"
  "gateway_catalog::tests::"
  "gateway_identity::tests::"
  "gateway_wire::tests::"
  "gateway::chat_reads::tests::"
  "gateway::questions::tests::"
  "gateway_server::tests::questions_require_a_v4_operator_with_explicit_scope"
  "gateway::session_ops::tests::"
  "gateway::session_feedback::tests::"
  "gateway::session_groups::tests::"
  "gateway::session_batch::tests::"
  "gateway::session_catalog::tests::"
  "gateway::session_files::tests::"
  "gateway::session_storage::tests::"
  "gateway::session_list::tests::"
  "gateway::session_streams::tests::"
  "gateway::session_branches::tests::"
  "gateway::discovery::"
  "gateway::runtime_reports::"
  "scheduler::tests::diagnostic_lane_reports"
  "gateway::openai_direct::tests::"
  "gateway::openai_audio::tests::"
  "gateway::openai_meter::tests::"
  "gateway::openai_meter::sessions::tests::"
  "gateway_server::tests::audio_upload_requires_an_authenticated_admin"
  "gateway::memory_provider::tests::"
  "gateway::workspace::tests::"
  "gateway_server::tests::anonymous_readers_are_not_private_data_operators"
  "gateway::config_lookup::tests::"
  "gateway::projects::tests::"
  "gateway::config_commit::tests::"
  "gateway_server::tests::config_mutations_require_admin_on_both_protocols"
  "gateway::cron_v4::tests::"
  "gateway::cron_runs::tests::"
  "persistent_memory::isolation_tests::"
  "atomic_snapshot::tests::"
  "gateway_server::tests::standalone_gateway_serves_control_plane_rpcs_without_upstream_runtime"
  "gateway_server::tests::standalone_gateway_authz_matrix_enforces_roles_and_scopes"
  "gateway_server::tests::broadcaster_backpressure_drop_if_slow_semantics"
  "gateway_server::tests::channel_webhook_route_aliases_are_supported"
  "gateway_server::tests::standalone_gateway_control_http_webhook_batch_ingest_dispatches_all_decisions"
)

for test_name in "${tests[@]}"; do
  echo "[parity] running CP1 fixture: ${test_name}"
  # Cargo returns success for zero matches. Require a real, non-ignored
  # passing test as well as a zero exit code for every fixture selector.
  fixture="$(cargo test --locked "${test_name}" -- --nocapture)"
  printf '%s\n' "$fixture"
  grep -Eq 'test result: ok[.] [1-9][0-9]* passed;' <<<"$fixture" || {
    echo "Missing or ignored CP1 fixture: $test_name" >&2
    exit 1
  }
done

echo "[parity] CP1 gate passed"

<!-- SPDX-License-Identifier: Apache-2.0 -->

# Porting the tests

The checklist of the Rust rewrite ([PERF_REWRITE_PLAN.md](PERF_REWRITE_PLAN.md), Q24). Each of today's 154 pytest tests (123 functions, some of them parametrized) gets a Rust counterpart in the step that replaces its module, or is covered by a case of the parity check (`bench/parity.py`). A step ticks its tests, and writes where each one went. Every box is ticked, and step 7 deleted the pytest files and the parity check: this page now records where each went. Test names are of the Rust tests unless a path says otherwise.

| Test file | Tests | Step | Goes to |
|---|---|---|---|
| `test_bus_channel.py` | 30 | 2, 4 | the protocol (the spec's test vectors, still read from `spec/bus-channel.md`): step 2; the client (how a channel starts, hellos): `netsim-core` `channel` tests, step 4 |
| `test_cli.py` | 22 | 4 | `rust/netsim/tests/cli.rs` (the binary against a fake ECU side), or a parity case where one covers it |
| `test_codec.py` | 7 | 2, 3 | `netsim-core` `codec` tests (step 2); `signal_bits` against `network.star`'s own, once networks load (step 3) |
| `test_door_e2e.py` | 2 | 4 | `rust/netsim/tests/door_e2e.rs`, against openEaC's Door, skipped as today without it |
| `test_ecu.py` | 4 | 4 | `netsim-core` `ecu` tests |
| `test_gui_server.py` | 25 | 5 | `rust/netsim/src/gui/tests.rs` (the server through HTTP, as unit tests of the binary: they need its modules), and `rust/netsim/tests/cli.rs` for the 2 that run the `netsim` binary; the `gui` parity case covers its API |
| `test_manifest.py` | 20 | 3 | `netsim-core` `manifest` tests |
| `test_network.py` | 7 | 3 | `netsim-core` `network` tests |
| `test_openeac_pins.py` | 1 | 3 | `netsim-core` test: the `starlark` crate is at openEaC's `generator/Cargo.lock` version |
| `test_rest_of_bus.py` | 5 | 4 | `netsim-core` `rest_of_bus` tests |
| `test_simulation.py` | 30 | 4 | `netsim-core` `simulation` tests |
| `test_spec_copy.py` | 1 | 2 | `netsim-core` test: `spec/bus-channel.md` is openEaC's, verbatim under its header |

## `test_bus_channel.py`

- [x] `test_a_channel_closed_before_anything_came`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_a_channel_starts_with_the_ecus_hello`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_a_group_longer_than_the_record_is_malformed`: `rust/netsim-core/tests/spec_vectors.rs`
- [x] `test_a_joined_channel_takes_the_hello_that_answers_its_request`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_a_late_hello_is_still_a_hello`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_a_lone_zero_is_not_the_first_run`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_an_unknown_protocol_version_is_refused`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_a_silent_running_ecu_is_taken_as_version_1`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_dropped_vector` (8 cases): `rust/netsim-core/tests/spec_vectors.rs`
- [x] `test_expect_hello_refuses_a_frame_first`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_frames_sent_to_the_ecu`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_joining_a_running_ecu_drops_up_to_the_first_zero`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_one_hello_request_when_the_reader_and_start_decide_it_at_once`: `netsim-core` `channel` unit tests (8 threads call the private `ask_hello_once` at once; one lock makes it race-free)
- [x] `test_request_hello_fails_without_an_answer`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_request_hello_on_a_channel_that_closes`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_request_hello_returns_the_controller_of_the_answer`: `rust/netsim-core/tests/bus_channel.rs`
- [x] `test_the_spec_has_vectors`: `rust/netsim-core/tests/spec_vectors.rs`
- [x] `test_valid_vector` (6 cases): `rust/netsim-core/tests/spec_vectors.rs`

## `test_cli.py`

- [x] `test_a_bad_manifest_is_a_usage_error`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_a_channel_closed_at_once_is_only_reported_closed`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_a_channel_that_cannot_be_reached`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_a_manifest_is_required`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_an_ecu_that_cannot_be_started`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_an_ecu_under_test_twice`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_a_network_that_does_not_load`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_an_unknown_protocol_version_exits_3`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_no_network_at_all`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_rest_of_bus_plays_the_bcm_and_traces_both_ways`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_rest_of_bus_quiet`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_rest_of_bus_starts_the_ecu_from_its_manifest`: `rust/netsim/tests/cli.rs`, with the test binary as the stand-in ECU (`stand_in_ecu`)
- [x] `test_run_a_missing_simulation_file`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_save_then_run_the_simulation`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_save_writes_nothing_for_a_simulation_that_is_refused`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_show_json`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_show_text`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_sigterm_while_starting_stops_netsim`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_the_network_comes_from_the_manifest`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_trace_decodes_what_the_ecu_sends`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_trace_of_a_silent_ecu_that_answers_the_hello_request`: `rust/netsim/tests/cli.rs`, on the `netsim` binary
- [x] `test_unknown_bus_and_ecu_are_usage_errors`: `rust/netsim/tests/cli.rs`, on the `netsim` binary

## `test_codec.py`

- [x] `test_command`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_initial_values`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_little_big_endian_and_signed_signals`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_physical_values`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_signal_bits_is_network_stars` (2 cases): `rust/netsim-core/tests/network.rs`
- [x] `test_signal_bits_is_network_stars_for_both_byte_orders`: `rust/netsim-core/tests/network.rs`

## `test_door_e2e.py`

- [x] `test_netsim_starts_the_door_from_its_manifest_and_plays_the_bcm`: `rust/netsim/tests/door_e2e.rs`
- [x] `test_the_library_runs_the_door_and_plays_the_bcm`: `rust/netsim/tests/door_e2e.rs`

## `test_ecu.py`

- [x] `test_a_line_printed_before_the_call_counts`: `rust/netsim-core/tests/ecu.rs` (a shell stands in for the ECU)
- [x] `test_drain_ignores_older_lines`: `rust/netsim-core/tests/ecu.rs` (a shell stands in for the ECU)
- [x] `test_each_line_is_read_once`: `rust/netsim-core/tests/ecu.rs` (a shell stands in for the ECU)
- [x] `test_on_console_sees_each_line`: `rust/netsim-core/tests/ecu.rs` (a shell stands in for the ECU)

## `test_gui_server.py`

- [x] `test_a_bad_manifest_is_refused`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_body_must_be_json`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_browser_back_after_a_restart_starts_its_trace_anew`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_browser_back_from_another_netsim_is_reset_first`: `rust/netsim/src/gui/tests.rs`
- [x] `test_adding_an_ecu_under_test_shows_its_network`: `rust/netsim/src/gui/tests.rs`
- [x] `test_another_host_or_origin_is_refused`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_reconnecting_browser_gets_only_what_it_missed`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_reconnecting_browser_gets_the_console_lines_it_missed`: `rust/netsim/src/gui/tests.rs`
- [x] `test_a_reused_connection_survives_a_body_that_was_not_needed`: `rust/netsim/src/gui/tests.rs`
- [x] `test_browse_shows_folders_and_netsim_files`: `rust/netsim/src/gui/tests.rs`
- [x] `test_listeners_get_events_in_seq_order_from_several_threads`: `rust/netsim/src/gui/tests.rs`
- [x] `test_malformed_requests_get_an_answer`: `rust/netsim/src/gui/tests.rs`
- [x] `test_netsim_gui_prints_its_url_and_stops_on_sigterm`: `rust/netsim/tests/cli.rs`
- [x] `test_save_then_open`: `rust/netsim/src/gui/tests.rs`
- [x] `test_start_shows_the_trace_live_and_to_a_late_browser`: `rust/netsim/src/gui/tests.rs`
- [x] `test_start_with_a_problem_says_it`: `rust/netsim/src/gui/tests.rs`
- [x] `test_stop_right_after_start_stops_the_simulation`: `rust/netsim/src/gui/tests.rs` (the test binary stands in for the slow ECU)
- [x] `test_the_api_needs_the_token`: `rust/netsim/src/gui/tests.rs`
- [x] `test_the_built_front_end_is_served`: `rust/netsim/src/gui/tests.rs` (the front end embedded at build time)
- [x] `test_the_front_end_is_served`: `rust/netsim/src/gui/tests.rs`
- [x] `test_the_library_never_imports_the_gui`: `rust/netsim/tests/cli.rs` (no HTTP crate among `netsim-core`'s dependencies)
- [x] `test_the_network_gives_the_units_of_its_signals`: `rust/netsim/src/gui/tests.rs`
- [x] `test_the_server_url_carries_the_token_in_its_fragment`: `rust/netsim/src/gui/tests.rs`
- [x] `test_the_simulation_stops_once_no_ecu_under_test_runs`: `rust/netsim/src/gui/tests.rs`
- [x] `test_without_a_built_front_end_the_page_says_how_to_build_it`: `rust/netsim/src/gui/tests.rs`

## `test_manifest.py`

- [x] `test_absolute_paths_stay`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_an_attach_only_manifest_has_no_process`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_a_program_without_a_slash_is_found_on_path`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_check_against_the_network`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_missing_file`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_not_json`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_only_format_application_ecu_and_channels_are_required`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_paths_are_relative_to_the_manifest`: `rust/netsim-core/tests/manifest.rs`
- [x] `test_refused` (12 cases): `rust/netsim-core/tests/manifest.rs`

## `test_network.py`

- [x] `test_a_broken_network_fails_at_its_line`: `rust/netsim-core/tests/network.rs`
- [x] `test_a_file_without_a_network`: `rust/netsim-core/tests/network.rs`
- [x] `test_a_file_with_two_networks_needs_a_value`: `rust/netsim-core/tests/network.rs`
- [x] `test_an_unknown_language_is_refused`: `rust/netsim-core/tests/network.rs`
- [x] `test_body_is_plain_data`: `rust/netsim-core/tests/network.rs`
- [x] `test_the_door_supplier_extends_the_body_network`: `rust/netsim-core/tests/network.rs`
- [x] `test_the_value_is_found_when_the_file_defines_one`: `rust/netsim-core/tests/network.rs`

## `test_openeac_pins.py`

- [x] `test_starlark_pyo3_is_at_openeacs_version`: `rust/netsim-core/tests/network.rs` (`starlark_is_at_openeacs_version`: the `starlark` crate against openEaC's `generator/Cargo.lock`)

## `test_rest_of_bus.py`

- [x] `test_buses_without_a_channel_are_not_played`: `rust/netsim-core/tests/rest_of_bus.rs`
- [x] `test_next_due_has_no_drift`: `netsim-core` `rest_of_bus` unit tests
- [x] `test_next_due_skips_missed_periods_instead_of_a_burst`: `netsim-core` `rest_of_bus` unit tests
- [x] `test_on_change_frames_go_out_once_at_start_then_on_change`: `rust/netsim-core/tests/rest_of_bus.rs`
- [x] `test_the_bcm_around_the_door`: `rust/netsim-core/tests/rest_of_bus.rs`

## `test_simulation.py`

- [x] `test_a_listening_channel_keeps_no_frames`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_an_ecu_that_cannot_start_is_not_played_where_no_ecu_under_test_runs`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_an_ecu_that_does_not_read_delays_only_itself`: `rust/netsim-core/tests/simulation.rs`, with 30,000 Frames instead of 3000: the writer batches its writes, so the socket's buffer fills later
- [x] `test_an_ecu_that_exits_before_serving_its_socket_fails_at_once`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_an_ecu_under_test_that_cannot_start_is_played_by_the_rest_of_bus`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_an_ecu_under_test_that_ends_mid_run_falls_silent`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_an_ecu_whose_launcher_returns_at_once_is_still_waited_for`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_a_network_file_that_is_missing`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_a_path_sharing_only_the_root_is_saved_absolute`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_a_simulation_can_start_again`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_a_simulation_file_round_trips_with_relative_paths`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_connecting_gives_up_when_the_ecu_side_is_gone`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_manifests_naming_different_networks_need_the_simulations`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_no_network_at_all`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_one_ecu_under_test_ending_leaves_the_others_running`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_only_format_and_ecus_are_required`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_refused` (8 cases): `rust/netsim-core/tests/simulation_file.rs`
- [x] `test_stop_aborts_a_start_waiting_for_a_socket`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_the_info_of_a_simulation`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_the_network_comes_from_the_manifests_when_they_agree`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_the_rest_of_bus_goes_to_every_ecu_under_test_on_its_bus_and_once_to_the_trace`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_the_rest_of_bus_leaves_out_every_ecu_under_test`: `rust/netsim-core/tests/simulation.rs`
- [x] `test_the_router_forwards_between_ecus_under_test`: `rust/netsim-core/tests/simulation.rs`

## `test_spec_copy.py`

- [x] `test_the_spec_is_openeacs`: `rust/netsim-core/tests/spec_copy.rs`

## The parity cases (`bench/parity.py`)

Step 7 retired the parity check with the Python netsim. Its cases that compared exact output became `rust/netsim/tests/outputs.rs`, against files of `rust/netsim/tests/expected/`, first recorded from the Python netsim; the others were already covered.

| Case | Now |
|---|---|
| `show-body-text`, `show-body-json`, `show-door-text`, `show-door-json` | `outputs.rs` `show` (the same expected files) |
| `show-synthetic-json` | `codec_vectors.rs` (818 random Signals); `show` of openEaC's networks |
| `trace-body-text`, `trace-body-jsonl` | `outputs.rs` `trace_edge_cases`, which adds another ECU's Frame sent by the Door (recorded from the Python netsim too) |
| `trace-synthetic-text`, `trace-synthetic-jsonl` | `codec_vectors.rs` `decode_and_physical_as_python`; `trace_edge_cases` for the lines |
| `rest-of-bus-door-text`, `rest-of-bus-door-jsonl` | `cli.rs` `rest_of_bus_plays_the_bcm_and_traces_both_ways`, `rest_of_bus_quiet` |
| `unknown-protocol-version` | `cli.rs` `an_unknown_protocol_version_exits_3`; `bus_channel.rs` `an_unknown_protocol_version_is_refused` |
| `save-and-run` | `cli.rs` `save_then_run_the_simulation`, `save_writes_nothing_for_a_simulation_that_is_refused` |
| `two-ecus-under-test` | `simulation.rs` `the_router_forwards_between_ecus_under_test`, `the_rest_of_bus_goes_to_every_ecu_under_test_on_its_bus_and_once_to_the_trace`, `one_ecu_under_test_ending_leaves_the_others_running` |
| `ecu-not-reading` | `simulation.rs` `an_ecu_that_does_not_read_delays_only_itself` |
| `attach-running` | `bus_channel.rs` `joining_a_running_ecu_drops_up_to_the_first_zero`, `a_joined_channel_takes_the_hello_that_answers_its_request`; `cli.rs` `trace_of_a_silent_ecu_that_answers_the_hello_request` |
| `gui` | `rust/netsim/src/gui/tests.rs`: the API, editing, start and stop, the event stream, history and reconnection |
| `errors` | `outputs.rs` `errors` (the same expected file); `cli.rs` usage errors |

<!-- SPDX-License-Identifier: Apache-2.0 -->

# Porting the tests

The checklist of the Rust rewrite ([PERF_REWRITE_PLAN.md](PERF_REWRITE_PLAN.md), Q24). Each of today's 154 pytest tests (123 functions, some of them parametrized) gets a Rust counterpart in the step that replaces its module, or is covered by a case of the parity check (`bench/parity.py`). A step ticks its tests, and writes where each one went. Ticked so far: steps 2 and 3. The pytest files are deleted in step 7, once every box is ticked.

| Test file | Tests | Step | Goes to |
|---|---|---|---|
| `test_bus_channel.py` | 30 | 2, 4 | the protocol (the spec's test vectors, still read from `spec/bus-channel.md`): step 2; the client (how a channel starts, hellos): `netsim-core` `channel` tests, step 4 |
| `test_cli.py` | 22 | 4 | `rust/netsim/tests/cli.rs` (the binary against a fake ECU side), or a parity case where one covers it |
| `test_codec.py` | 7 | 2, 3 | `netsim-core` `codec` tests (step 2); `signal_bits` against `network.star`'s own, once networks load (step 3) |
| `test_door_e2e.py` | 2 | 4 | `rust/netsim/tests/door_e2e.rs`, against openEaC's Door, skipped as today without it |
| `test_ecu.py` | 4 | 4 | `netsim-core` `ecu` tests |
| `test_gui_server.py` | 25 | 5 | `rust/netsim/tests/gui.rs` (the server through HTTP); the `gui` parity case covers its API |
| `test_manifest.py` | 20 | 3 | `netsim-core` `manifest` tests |
| `test_network.py` | 7 | 3 | `netsim-core` `network` tests |
| `test_openeac_pins.py` | 1 | 3 | `netsim-core` test: the `starlark` crate is at openEaC's `generator/Cargo.lock` version |
| `test_rest_of_bus.py` | 5 | 4 | `netsim-core` `rest_of_bus` tests |
| `test_simulation.py` | 30 | 4 | `netsim-core` `simulation` tests |
| `test_spec_copy.py` | 1 | 2 | `netsim-core` test: `spec/bus-channel.md` is openEaC's, verbatim under its header |

## `test_bus_channel.py`

- [ ] `test_a_channel_closed_before_anything_came`
- [ ] `test_a_channel_starts_with_the_ecus_hello`
- [x] `test_a_group_longer_than_the_record_is_malformed`: `rust/netsim-core/tests/spec_vectors.rs`
- [ ] `test_a_joined_channel_takes_the_hello_that_answers_its_request`
- [ ] `test_a_late_hello_is_still_a_hello`
- [ ] `test_a_lone_zero_is_not_the_first_run`
- [ ] `test_an_unknown_protocol_version_is_refused`
- [ ] `test_a_silent_running_ecu_is_taken_as_version_1`
- [x] `test_dropped_vector` (8 cases): `rust/netsim-core/tests/spec_vectors.rs`
- [ ] `test_expect_hello_refuses_a_frame_first`
- [ ] `test_frames_sent_to_the_ecu`
- [ ] `test_joining_a_running_ecu_drops_up_to_the_first_zero`
- [ ] `test_one_hello_request_when_the_reader_and_start_decide_it_at_once`
- [ ] `test_request_hello_fails_without_an_answer`
- [ ] `test_request_hello_on_a_channel_that_closes`
- [ ] `test_request_hello_returns_the_controller_of_the_answer`
- [x] `test_the_spec_has_vectors`: `rust/netsim-core/tests/spec_vectors.rs`
- [x] `test_valid_vector` (6 cases): `rust/netsim-core/tests/spec_vectors.rs`

## `test_cli.py`

- [x] `test_a_bad_manifest_is_a_usage_error`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary
- [ ] `test_a_channel_closed_at_once_is_only_reported_closed`
- [ ] `test_a_channel_that_cannot_be_reached`
- [ ] `test_a_manifest_is_required`
- [ ] `test_an_ecu_that_cannot_be_started`
- [x] `test_an_ecu_under_test_twice`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary
- [x] `test_a_network_that_does_not_load`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary
- [ ] `test_an_unknown_protocol_version_exits_3`
- [x] `test_no_network_at_all`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [ ] `test_rest_of_bus_plays_the_bcm_and_traces_both_ways`
- [ ] `test_rest_of_bus_quiet`
- [ ] `test_rest_of_bus_starts_the_ecu_from_its_manifest`
- [ ] `test_run_a_missing_simulation_file`
- [ ] `test_save_then_run_the_simulation`
- [ ] `test_save_writes_nothing_for_a_simulation_that_is_refused`
- [x] `test_show_json`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary
- [x] `test_show_text`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary
- [ ] `test_sigterm_while_starting_stops_netsim`
- [ ] `test_the_network_comes_from_the_manifest`
- [ ] `test_trace_decodes_what_the_ecu_sends`
- [ ] `test_trace_of_a_silent_ecu_that_answers_the_hello_request`
- [x] `test_unknown_bus_and_ecu_are_usage_errors`: `rust/netsim/tests/cli.rs`, on the `netsim-rs` binary

## `test_codec.py`

- [x] `test_command`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_initial_values`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_little_big_endian_and_signed_signals`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_physical_values`: `netsim-core` `codec` tests, on the Body's Frames made by hand (step 3 loads them from `body.star`); `tests/codec_vectors.rs` checks the codec against the Python one on 818 Signals
- [x] `test_signal_bits_is_network_stars` (2 cases): `rust/netsim-core/tests/network.rs`
- [x] `test_signal_bits_is_network_stars_for_both_byte_orders`: `rust/netsim-core/tests/network.rs`

## `test_door_e2e.py`

- [ ] `test_netsim_starts_the_door_from_its_manifest_and_plays_the_bcm`
- [ ] `test_the_library_runs_the_door_and_plays_the_bcm`

## `test_ecu.py`

- [ ] `test_a_line_printed_before_the_call_counts`
- [ ] `test_drain_ignores_older_lines`
- [ ] `test_each_line_is_read_once`
- [ ] `test_on_console_sees_each_line`

## `test_gui_server.py`

- [ ] `test_a_bad_manifest_is_refused`
- [ ] `test_a_body_must_be_json`
- [ ] `test_a_browser_back_after_a_restart_starts_its_trace_anew`
- [ ] `test_a_browser_back_from_another_netsim_is_reset_first`
- [ ] `test_adding_an_ecu_under_test_shows_its_network`
- [ ] `test_another_host_or_origin_is_refused`
- [ ] `test_a_reconnecting_browser_gets_only_what_it_missed`
- [ ] `test_a_reconnecting_browser_gets_the_console_lines_it_missed`
- [ ] `test_a_reused_connection_survives_a_body_that_was_not_needed`
- [ ] `test_browse_shows_folders_and_netsim_files`
- [ ] `test_listeners_get_events_in_seq_order_from_several_threads`
- [ ] `test_malformed_requests_get_an_answer`
- [ ] `test_netsim_gui_prints_its_url_and_stops_on_sigterm`
- [ ] `test_save_then_open`
- [ ] `test_start_shows_the_trace_live_and_to_a_late_browser`
- [ ] `test_start_with_a_problem_says_it`
- [ ] `test_stop_right_after_start_stops_the_simulation`
- [ ] `test_the_api_needs_the_token`
- [ ] `test_the_built_front_end_is_served`
- [ ] `test_the_front_end_is_served`
- [ ] `test_the_library_never_imports_the_gui`
- [ ] `test_the_network_gives_the_units_of_its_signals`
- [ ] `test_the_server_url_carries_the_token_in_its_fragment`
- [ ] `test_the_simulation_stops_once_no_ecu_under_test_runs`
- [ ] `test_without_a_built_front_end_the_page_says_how_to_build_it`

## `test_manifest.py`

- [x] `test_absolute_paths_stay`: `rust/netsim-core/tests/manifest.rs`
- [ ] `test_an_attach_only_manifest_has_no_process`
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

- [ ] `test_buses_without_a_channel_are_not_played`
- [ ] `test_next_due_has_no_drift`
- [ ] `test_next_due_skips_missed_periods_instead_of_a_burst`
- [ ] `test_on_change_frames_go_out_once_at_start_then_on_change`
- [ ] `test_the_bcm_around_the_door`

## `test_simulation.py`

- [ ] `test_a_listening_channel_keeps_no_frames`
- [ ] `test_an_ecu_that_cannot_start_is_not_played_where_no_ecu_under_test_runs`
- [ ] `test_an_ecu_that_does_not_read_delays_only_itself`
- [ ] `test_an_ecu_that_exits_before_serving_its_socket_fails_at_once`
- [ ] `test_an_ecu_under_test_that_cannot_start_is_played_by_the_rest_of_bus`
- [ ] `test_an_ecu_under_test_that_ends_mid_run_falls_silent`
- [ ] `test_an_ecu_whose_launcher_returns_at_once_is_still_waited_for`
- [x] `test_a_network_file_that_is_missing`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_a_path_sharing_only_the_root_is_saved_absolute`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [ ] `test_a_simulation_can_start_again`
- [x] `test_a_simulation_file_round_trips_with_relative_paths`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [ ] `test_connecting_gives_up_when_the_ecu_side_is_gone`
- [x] `test_manifests_naming_different_networks_need_the_simulations`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [ ] `test_no_network_at_all`
- [ ] `test_one_ecu_under_test_ending_leaves_the_others_running`
- [x] `test_only_format_and_ecus_are_required`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [x] `test_refused` (8 cases): `rust/netsim-core/tests/simulation_file.rs`
- [ ] `test_stop_aborts_a_start_waiting_for_a_socket`
- [ ] `test_the_info_of_a_simulation`
- [x] `test_the_network_comes_from_the_manifests_when_they_agree`: `rust/netsim-core/tests/simulation_file.rs` (`SimulationSetup::check`, the part of `create` before the Simulation)
- [ ] `test_the_rest_of_bus_goes_to_every_ecu_under_test_on_its_bus_and_once_to_the_trace`
- [ ] `test_the_rest_of_bus_leaves_out_every_ecu_under_test`
- [ ] `test_the_router_forwards_between_ecus_under_test`

## `test_spec_copy.py`

- [x] `test_the_spec_is_openeacs`: `rust/netsim-core/tests/spec_copy.rs`

<!-- SPDX-License-Identifier: Apache-2.0 -->

# Sharing buses through SIL Kit

[SIL Kit](https://github.com/vectorgrp/sil-kit) is a library with which programs share simulated CAN buses. With it, **outside tools** (a virtual ECU of another company, a simulation model with a CAN interface) can join the buses of a Simulation, next to your ECUs under test.

```
 ECU under test ◄── Bus Channel ──► netsim ◄── SIL Kit bus ──► outside tool
 (openEaC's Door)                   Rest of Bus, Trace         (playing the Bcm)
```

## What you need

- SIL Kit 5 for Linux: unpack a [release](https://github.com/vectorgrp/sil-kit/releases). netsim uses its `lib/libSilKit.so`, and does not contain it.
- Its registry running, through which programs find each other: `sil-kit-registry`, in the release's `bin/`. netsim does not start it.

## Running

```
sil-kit-registry &
netsim rest-of-bus --manifest examples/door.host.ecu.json \
    --silkit-bus Body=CAN1 --silkit-ecu Bcm \
    --silkit-library ~/SilKit/lib/libSilKit.so
```

This shares the bus `Body` under the name `CAN1`, and leaves the ECU `Bcm` to an outside tool. Then start the tool, with the same registry and the CAN network (SIL Kit's word for a bus) `CAN1`. Programs may start in any order after the registry, and join and leave while the Simulation runs: notes say so. But a tool that needs a Frame sent only on change must be there before netsim: the Rest of Bus sends such a Frame once, when the Simulation starts.

```
netsim: silkit: SIL Kit 5.0.9: joined silkit://localhost:8500 as netsim
netsim: silkit: sharing bus Body as CAN1
netsim: silkit: played outside: Bcm
netsim: silkit: Bcm joined SIL Kit
```

What outside tools send is in the Trace as `ext`. `--save` keeps the options (but the library) in a Simulation file, which `netsim run` and `netsim gui` run; give them `--silkit-library` too. The GUI cannot edit a connection yet. [The command line](cli.md#options-shared-by-several-commands) lists the options.

**Name every ECU that a tool plays.** Otherwise the Rest of Bus plays it as well, and both send its Frames. The Trace flags the tool's: `[sent by Bcm in the network]`. The other way round, an ECU you name and no tool plays is silent. It is also silent on the buses you do not share, with a note: `Bcm is not played on bus Chassis, which silkit does not share`.

## Without an ECU under test

netsim can also play a network for outside tools alone: leave `--manifest` out, and give the network. It runs until you stop it.

```
netsim rest-of-bus --network ../openEaC/testbed/networks/oem/body.star \
    --silkit-bus Body=CAN1 --silkit-ecu Bcm --silkit-library ~/SilKit/lib/libSilKit.so
```

`netsim trace` with the same options only listens, and prints what the tools send.

## Limits

- **Host time only.** SIL Kit gives no Frame its sender's time, so an outside tool cannot judge an ECU under test's periods: judge them in the Trace, in ECU time. Runs are not repeatable.
- **Virtual time is not supported.** A tool that uses SIL Kit's virtual time does not wait for netsim, and may run far ahead of it. Tell it to follow the host's clock (Vector's FMU importer: `--time-sync-mode unsynchronized`).
- **Classic CAN data frames only**, of up to 8 bytes. CAN FD and remote frames from outside are dropped, with a note and a count.
- **CAN Frames only.** A model that exchanges plain values, as most FMUs do, needs something that puts them in Frames.
- **A paused tool costs memory.** SIL Kit keeps every Frame for a tool that does not read (paused in a debugger, for example) in netsim's memory, without a limit or a note: about 200 bytes per Frame. The tool gets them all when it goes on.
- SIL Kit's CAN has no arbitration and no bus errors.
- A program's name on a registry is unique. For two netsims on one registry, give one another `--silkit-name`.
- Two connections of a Simulation file on one registry must not give two buses the same name outside: they would be one bus there. netsim does not check it.

## When it does not work

| Note | What to do |
|---|---|
| `cannot load the SIL Kit library: …` | Give the path of `libSilKit.so` with `--silkit-library`. |
| `… is SIL Kit 4…: netsim needs SIL Kit 5` | Use a SIL Kit 5 library. |
| `… Failed to connect to SIL Kit Registry …` | Start `sil-kit-registry`, or give its URI with `--silkit-registry`. |
| `… A participant with the same name 'netsim' already exists …` | Give another `--silkit-name`. |
| `SilKitRegistry left SIL Kit` | The registry ended. Tools already joined go on; for others to join, start it again, then the Simulation too. |
| The tool joined, but no Frame goes through | It must use the same CAN network name: the one after `=` in `--silkit-bus`, else the bus's. |

When netsim cannot join, it exits with status 1, without having started an ECU.

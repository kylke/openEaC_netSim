<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Rest of Bus

The Rest of Bus plays the ECUs of the network that are not under test: it sends their Frames as the network says. It is given a network, the ECUs under test (one name or a set), and the buses it may send on, each with something to send through: a Bus Channel (in the library), or the router of a bus (in a Simulation).

## Which Frames

Every Frame whose sender is not an ECU under test, on a bus it was given. In a Simulation, the ECUs played outside are left out the same way ([Outside connections](simulation.md#outside-connections)). The others are never sent.

## Values

Each Signal of those Frames has a current value, starting at its `init`. `set(Signal=value, …)` changes them (a raw value; a Signal the Rest of Bus does not send is an error, and the call then changes no value). Each Frame is encoded from its Signals' current values when it is sent ([Encoding](networks.md#encoding)).

Neither the command line nor the GUI calls `set()` yet: from them, every Frame carries its initial values. openEaC's Black-box Tests call it.

## When

In host time, on its own thread, once started ([Simulation time](simulation-time.md#the-clock) has its own schedule, which never skips a send):

1. Each **on-change** Frame is sent once, at once, with its initial values.
2. Each **periodic** and **mixed** Frame is sent at once, then every `period_ms`, in host time. The protocol gives the bus side no bus time, so host time is all there is.
3. An **on-change** or **mixed** Frame is also sent when `set()` changes the value of one of its Signals (on the caller's thread). Setting a Signal to the value it has sends nothing.

### The schedule of a periodic Frame

After sending a Frame that was due at `due`, its next time is `due + period`: periods do not drift with the time sending takes. But when the host fell more than a period behind (`due + period` is already past), its next time is `now + period`: the missed sends are **skipped**, never sent as a burst.

Neither the skipped sends nor how late a send went out are counted or reported: host time says nothing of an ECU's timing ([ADR 0005](../../adr/0005-netsim-judges-no-timing.md)).

The thread sleeps until the earliest next time, and wakes at once when stopped.

## Silencing an ECU

`silence(ecu)` stops sending that ECU's Frames, periodic or on change, until `resume(ecu)`. openEaC's Black-box Tests use it to check a Receiver timeout of the ECU under test.

## Errors

A write error on a Bus Channel (the ECU side went away) stops the Rest of Bus's thread, keeping the error. In a Simulation, the routers never raise, so it runs until stopped.

## Stopping

`stop()` stops the thread and waits for it.

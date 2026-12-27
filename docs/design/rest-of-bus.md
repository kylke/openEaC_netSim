<!-- SPDX-License-Identifier: Apache-2.0 -->

# The Rest of Bus

The Rest of Bus plays the ECUs of the network that are not under test: it sends their Frames as the network says. It is given a network, the ECUs under test, and the buses it may send on, each with something to send through.

## Which Frames

Every Frame whose sender is not an ECU under test, on a bus it was given. In a Simulation, the ECUs played outside are left out the same way ([Outside connections](simulation.md#outside-connections)). The others are never sent.

## Values

Each Signal of those Frames has a current value, starting at its `init`. `set(&[("LockRequest", 1), …])` changes them. The values are raw. A Signal the Rest of Bus does not send is an error, and the call then changes no value. Each Frame is encoded from its Signals' current values when it is sent ([Encoding](networks.md#encoding)).

Neither the command line nor the GUI calls `set()`: from them, every Frame carries its initial values. openEaC's Black-box Tests call it.

## When

The Simulation's [clock](simulation-time.md#the-clock) says when, at the start of each Step (`Schedule::send_due(now)`):

1. When it starts, every **on-change** Frame is sent once, then every **periodic** and **mixed** one, each group in the network's order. They carry the values of that moment: the initial ones, unless `set()` has changed them.
2. Each **periodic** and **mixed** Frame is then sent every `period_ms`: at the first Step that starts at its time or after it. Its periods do not drift. With a Step longer than its period, it is sent once per Step. Those due at the same Step go in the network's order.
3. An **on-change** or **mixed** Frame is also sent when `set()` changes the value of one of its Signals. Setting a Signal to the value it has sends nothing.

## Silencing an ECU

`silence(ecu)` stops sending that ECU's Frames, periodic or on change, until `resume(ecu)`. openEaC's Black-box Tests use it to check a Receiver timeout of the ECU under test.

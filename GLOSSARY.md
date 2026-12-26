# Network Simulator

A host-side tool that plays the Bus Side of the Bus Channels of emulated ECUs: it runs ECU Applications as ECUs under test, simulates the Rest of Bus around them from a network model, and shows the Frames it sees. Terms marked _(openEaC)_ are openEaC's, with the same name and meaning: their definitions here keep what netsim needs, and openEaC's `GLOSSARY.md` has them in full.

## Network

**Network Description** _(openEaC)_:
The shared description of the buses, ECUs, Frames, PDUs and Signals of a vehicle network, delivered by the OEM and never edited by anyone else; Network Extensions add to it, and every reader sees the same result.
_Avoid_: DBC, communication matrix, network config, system extract

**OEM** _(openEaC)_:
The vehicle maker; it owns the vehicle network and delivers its Network Description.
_Avoid_: car maker, customer

**Network Extension** _(openEaC)_:
A file in which one Contributor adds to a Network Description or to another Network Extension; it never changes a fact already set.
_Avoid_: layer, overlay, patch, ECU extract

**Contributor** _(openEaC)_:
The party that owns a Network Description or a Network Extension (the OEM, a supplier) and the ECUs it is responsible for.
_Avoid_: layer, owner (alone), vendor

**Network Language** _(openEaC)_:
The version of the network model a Network Description or Network Extension is written for.
_Avoid_: schema, format version

**ECU** _(openEaC)_:
A node of the network, owned by one Contributor.
_Avoid_: node, controller, Application (when the network role is meant)

**Sender**, **Receiver** _(openEaC)_:
An ECU's end of a PDU or Signal; facts that belong to one ECU (such as a Receiver's timeout) sit on its Sender or Receiver.
_Avoid_: port, node

**Frame** _(openEaC)_:
What one ECU puts on a bus: its identifier and length, carrying one PDU (Network Language 1).
_Avoid_: message, L-PDU

**PDU** _(openEaC)_:
A unit the communication stack sends or receives, with its transmission mode (periodic, on change, mixed), placed in a Frame; it carries Signals.
_Avoid_: I-PDU, message, Frame (when the PDU is meant)

**Signal** _(openEaC)_:
A named value packed at a fixed position in a PDU, with an optional Conversion to a physical value.
_Avoid_: ComSignal, ISignal

**Conversion** _(openEaC)_:
The rule that turns a Signal's raw value into its physical value: linear (factor, offset, unit) or a table of named values.
_Avoid_: CompuMethod, scaling, encoding

## Bus

**ECU Application** _(openEaC)_:
An Application that implements one ECU of a Network Description and contains no test code; its buses leave the emulator through Bus Channels.
_Avoid_: firmware, ECU image

**Bus Channel** _(openEaC)_:
The byte stream through which an emulated CAN controller's Frames leave the emulator, one per controller; it has a single client.
_Avoid_: virtual bus, tunnel, CAN socket

**Bus Side** _(openEaC)_:
The program at the other end of a Bus Channel; this tool's role.
_Avoid_: far end, peer

**Outside connection**:
A Simulation's link to programs or hardware outside it, through which they share some of its buses; the first kind is SIL Kit.
_Avoid_: bridge, gateway, adapter

**Outside tool**:
A program that joins a bus of a Simulation through SIL Kit, and is neither the Network Simulator nor an ECU under test.
_Avoid_: participant, peer, client

**SIL Kit bus**:
A bus of the network that a Simulation shares with outside tools through SIL Kit, which calls it a "network".
_Avoid_: SIL Kit network, bridge

**ECU time**:
The ECU's own clock, carried by each Frame it sends (`time_us`); the only time in which its periods and timeouts are judged.
_Avoid_: timestamp, arrival time

**Host time**:
The clock of the computer netsim runs on, in which netsim schedules the Rest of Bus and stamps what it sends; it says nothing of an ECU's timing.
_Avoid_: real time, bus time

**Simulation time**:
The one clock shared by the ECUs under test, the Rest of Bus and the Trace, which moves on only when every ECU under test has finished its Step.
_Avoid_: virtual time, bus time, lockstep

**Step**:
The stretch of Simulation time an ECU under test runs before it stops, hands over the Frames it sent and waits for the next one.
_Avoid_: tick, cycle, slice

**ECU under test**:
An ECU that an ECU Application plays on its Bus Channels, and that the Bus Side therefore leaves out of the Rest of Bus; a Simulation may have several.
_Avoid_: DUT, target, device

**Rest of Bus** _(openEaC)_:
The other ECUs of a network, simulated by the Bus Side of a Bus Channel.
_Avoid_: residual bus, restbus, peer

**Trace**:
The Frames seen on the buses of a Simulation in order, those the ECUs under test send, those the Rest of Bus sends and those that come from an outside connection, each decoded into its Signals.
_Avoid_: log, dump, capture

**ECU Manifest**:
The file that tells the Network Simulator how to run one ECU Application and attach to it: the ECU it plays, the network it implements, how to start it, and which Bus Channel is on which bus. It is written by hand next to the ECU Application, one per build of it, or a build writes it.
_Avoid_: ECU description, run description, config

**Simulation**:
One run of the Network Simulator: a network, the ECUs under test added to it from their ECU Manifests (none is needed when an outside connection shares a bus), the Rest of Bus played around them, the outside connections that share its buses, and their Trace.
_Avoid_: session, scenario (openEaC's Scenario is something else), project

**Simulation file**:
The file that saves what a Simulation is made of (its network, its ECUs under test by their ECU Manifests, its outside connections, whether the Rest of Bus is played), so that it can be run again.
_Avoid_: project file, session file, config

**Note**:
A message the Network Simulator gives the person running a Simulation, about it or one of its ECUs under test (how a Bus Channel started, why an ECU under test ended); not part of the Trace.
_Avoid_: log, warning, message (alone)

**Host Run** _(openEaC)_:
A build and test run of openEaC's Test Bed with the tools installed on the host instead of in its Dev Container.
_Avoid_: native build, local build

**Network Simulator**:
This tool: the Bus Side that runs ECU Applications as ECUs under test on one simulated network, plays the Rest of Bus around them and shows the Trace, from its command or its GUI.
_Avoid_: rest-bus tool, harness, CANoe

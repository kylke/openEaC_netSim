# SPDX-License-Identifier: Apache-2.0
"""Runs an ECU Application: the command that starts its emulator (e.g. the run
script openEaC's build generates), its Bus Channels and its console."""
import os
import queue
import re
import subprocess
import threading
import time

from .channel import BusChannel


class Ecu:
    """command: the command starting the ECU (a path, or a list of arguments);
    channels: bus name -> Unix socket path of the Bus Channel of the controller
    connected to that bus, in the order of the controllers (the emulator serves
    them in that order). Optional listeners, called on reader threads:
    on_received(bus, frame) and on_sent(bus, frame) for each channel's Frames,
    attached before anything is read; on_console(line) for each console line.
    queue_received=False: the channels keep no frames for receive() (a client
    that only listens). exits_with_ecu=True: the command runs as long as the
    ECU does (it is the emulator, not a launcher that returns at once), so
    connecting gives up as soon as it exits instead of waiting connect_timeout."""

    def __init__(
        self, command, channels, connect_timeout=5.0, cwd=None, on_received=None, on_sent=None, on_console=None, queue_received=True,
        exits_with_ecu=False,
    ):
        self.command = [command] if isinstance(command, (str, os.PathLike)) else list(command)
        self.channel_paths = dict(channels)
        self.connect_timeout = connect_timeout
        self.cwd = cwd
        self.on_received, self.on_sent, self.on_console = on_received, on_sent, on_console
        self.queue_received = queue_received
        self.exits_with_ecu = exits_with_ecu
        self.channels = {}
        self.console = []
        self._lines = queue.Queue()
        self.process = None

    def start(self):
        for path in self.channel_paths.values():
            if os.path.exists(path):
                os.unlink(path)
        self.process = subprocess.Popen(
            self.command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, cwd=self.cwd
        )
        threading.Thread(target=self._read_console, daemon=True).start()
        try:
            # The emulator serves each channel in turn and starts the CPU once all are connected.
            for bus, path in self.channel_paths.items():
                listeners = {}
                if self.on_received is not None:
                    listeners["on_received"] = lambda frame, bus=bus: self.on_received(bus, frame)
                if self.on_sent is not None:
                    listeners["on_sent"] = lambda frame, bus=bus: self.on_sent(bus, frame)
                self.channels[bus] = BusChannel(
                    path,
                    self.connect_timeout,
                    alive=(lambda: self.process.poll() is None) if self.exits_with_ecu else None,
                    queue_received=self.queue_received,
                    **listeners,
                )
            for channel in self.channels.values():
                channel.expect_hello()
        except BaseException:
            self.stop()
            raise
        return self

    def _read_console(self):
        for line in self.process.stdout:
            line = line.rstrip("\r\n")
            self.console.append(line)
            self._lines.put(line)
            if self.on_console is not None:
                self.on_console(line)

    def wait_console(self, pattern, timeout=2.0):
        """Waits for the next console line matching the regular expression
        pattern, among the lines not read yet: each line is read once, by a
        wait_console() (the lines before the match too) or by drain_console().
        Lines printed before the call count, so an effect printed between an
        action and this call is not missed; to ignore older lines, call
        drain_console() before the action. Returns the line."""
        deadline = time.monotonic() + timeout
        regex = re.compile(pattern)
        while True:
            try:
                line = self._lines.get(timeout=max(0.0, deadline - time.monotonic()))
            except queue.Empty:
                raise AssertionError(f"no console line matching {pattern!r} within {timeout} s; console: {self.console}")
            if regex.search(line):
                return line

    def drain_console(self):
        """Marks every console line printed so far as read: the next
        wait_console() only sees later lines."""
        while not self._lines.empty():
            self._lines.get_nowait()

    def stop(self):
        for channel in self.channels.values():
            channel.close()
        if self.process is not None and self.process.poll() is None:
            # SIGTERM first: a wrapper (a container run) can then stop what it started.
            self.process.terminate()
            try:
                self.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        for path in self.channel_paths.values():
            if os.path.exists(path):
                os.unlink(path)

    def __enter__(self):
        return self.start()

    def __exit__(self, *exc):
        self.stop()

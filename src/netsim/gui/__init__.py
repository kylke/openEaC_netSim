# SPDX-License-Identifier: Apache-2.0
"""The GUI (adr/0003): a web front end served by netsim on 127.0.0.1. It is
one front end of the Simulation, like the CLI: the Workspace holds what the
GUI edits and runs, the server turns HTTP into calls on it, and the browser
only displays. Nothing in netsim's library imports this package."""
from .server import serve
from .workspace import Workspace, WorkspaceError

__all__ = ["Workspace", "WorkspaceError", "serve"]

"""Hermes inspection and proposal tools for a single synthetic Layout workspace."""
import json
from pathlib import Path
import subprocess
import sys

from mcp.server.mcpserver import MCPServer


def serve(binary, workspace):
    server = MCPServer('time-stone-dry-run-layout')

    def invoke(message):
        process = subprocess.run([binary, '--workspace', workspace, '--layout-fixture', '--dry-run'],
                                 input=json.dumps(message).encode(), capture_output=True, timeout=20)
        packet = json.loads(process.stdout)
        if process.returncode or not packet['ok']:
            raise ValueError('Layout request refused')
        return json.dumps(packet['result'])

    @server.tool()
    def observe_layout() -> str:
        """Read the current layout and revision of the disposable document."""
        return invoke({'command': 'observe'})

    @server.tool()
    def propose_layout(operation_id: str, revision: int) -> str:
        """Propose an allowlisted layout change at its observed revision."""
        if operation_id not in ('set_compact', 'set_spacious'):
            raise ValueError('Layout operation outside proposal scope')
        return invoke({'command': 'propose', 'operation_id': operation_id, 'revision': revision})

    server.run()


if __name__ == '__main__':
    binary, workspace = (Path(arg).resolve(strict=True) for arg in sys.argv[1:])
    serve(binary, workspace)

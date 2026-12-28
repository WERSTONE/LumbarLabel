"""Entry point for the retired PySide6 desktop UI.

Use ``run-tauri.ps1`` for the Tauri desktop app or ``run-web.ps1`` for the
browser-based web UI. The Python API sidecar is also runnable directly with
``python -m lumbarlabel.api``.
"""
from __future__ import annotations

import sys


def main() -> int:
    print(
        "The legacy PySide6 desktop UI has been retired.\n"
        "Use run-tauri.ps1 (Tauri desktop app) or run-web.ps1 (browser UI).\n"
        "For the API sidecar only: python -m lumbarlabel.api --help",
        file=sys.stderr,
    )
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

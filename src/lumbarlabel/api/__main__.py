"""CLI entry point: ``python -m lumbarlabel.api``."""

from .server import main

if __name__ == "__main__":
    raise SystemExit(main())

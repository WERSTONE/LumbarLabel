"""Command line entry points for batch export/QC."""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

from .core.export import export_all, export_csv, export_labelme


def _export(args) -> int:
    root = Path(args.subject).expanduser().resolve()
    out = Path(args.out).expanduser().resolve()
    if not root.is_dir():
        print(f"subject not found: {root}", file=sys.stderr)
        return 2
    if args.format == "csv":
        path, rows = export_csv(root, out)
        print(f"csv: {path} ({rows} rows)")
    elif args.format == "labelme":
        path, images = export_labelme(root, out)
        print(f"labelme: {path} ({images} images)")
    else:
        result = export_all(root, out)
        print(f"csv: {result['csv']} ({result['csv_rows']} rows)")
        print(f"labelme: {result['labelme_dir']} ({result['labelme_images']} images)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="lumbarlabel")
    sub = parser.add_subparsers(dest="command", required=True)
    export = sub.add_parser("export", help="export annotations of one subject")
    export.add_argument("subject", help="subject folder (the one containing .anno)")
    export.add_argument("--out", required=True, help="output directory")
    export.add_argument(
        "--format", choices=["csv", "labelme", "all"], default="all", help="export format"
    )
    export.set_defaults(func=_export)
    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    raise SystemExit(main())

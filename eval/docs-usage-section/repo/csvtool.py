#!/usr/bin/env python3
"""Convert a CSV file to JSON.

Reads the CSV file given with --input, using its first row as the field names, and writes each
row as a JSON object. The JSON goes to the file given with --output, or to stdout when --output
isn't set. With --verbose, each row is printed as it's read.
"""

import argparse
import csv
import json
import sys


def parse_args(argv=None):
    """Parse the command line."""
    parser = argparse.ArgumentParser(description="Convert a CSV file to JSON.")
    parser.add_argument(
        "--input",
        required=True,
        metavar="PATH",
        help="the CSV file to read",
    )
    parser.add_argument(
        "--output",
        metavar="PATH",
        default=None,
        help="where the JSON goes (default: stdout)",
    )
    parser.add_argument(
        "--verbose",
        action="store_true",
        help="print each row as it's read",
    )
    return parser.parse_args(argv)


def convert(input_path, output_path=None, verbose=False):
    """Read the CSV at input_path and write its rows as JSON."""
    with open(input_path, newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source))
    if verbose:
        for row in rows:
            print(row, file=sys.stderr)
    text = json.dumps(rows, indent=2)
    if output_path:
        with open(output_path, "w", encoding="utf-8") as target:
            target.write(text + "\n")
    else:
        print(text)


def main(argv=None):
    args = parse_args(argv)
    convert(args.input, args.output, args.verbose)
    return 0


if __name__ == "__main__":
    sys.exit(main())
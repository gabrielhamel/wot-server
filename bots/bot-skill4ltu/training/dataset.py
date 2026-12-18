"""Run the Rust sampler once per battle and persist one row group per battle."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess

import pyarrow as pa
import pyarrow.parquet as pq


def build(decoder, directory, output):
    seen = set()
    with pq.ParquetWriter(output, SCHEMA) as writer:
        for replay in sorted(directory.glob("*.wotreplay")):
            with replay.open("rb") as source:
                digest = hashlib.file_digest(source, "sha256").hexdigest()
            if digest in seen:
                continue
            seen.add(digest)
            result = subprocess.run(
                [decoder, replay], check=True, stdout=subprocess.PIPE
            )
            rows = [json.loads(line) for line in result.stdout.splitlines()]
            if rows:
                columns = [[digest] * len(rows), *zip(*rows)]
                writer.write_table(pa.Table.from_arrays(columns, schema=SCHEMA))
                print(replay.name, len(rows), flush=True)


SCHEMA = pa.schema(
    [
        ("battle", pa.string()),
        ("millis", pa.uint32()),
        ("history", pa.list_(pa.list_(pa.float32(), 9), 10)),
        ("throttle", pa.uint8()),
        ("steering", pa.uint8()),
        ("forward", pa.float32()),
        ("right", pa.float32()),
    ]
)

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("decoder", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.decoder, args.directory, args.output)

#!/usr/bin/env python3
"""Summarize an xctrace Time Profiler XML export without environment data."""
import argparse
import collections
import json
import xml.etree.ElementTree as ET
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("input", type=Path)
parser.add_argument("output", type=Path)
args = parser.parse_args()
root = ET.parse(args.input).getroot()
definitions = {element.attrib["id"]: element for element in root.iter() if "id" in element.attrib}


def resolve(element):
    return definitions.get(element.get("ref"), element)


threads = collections.Counter()
sql_on_main = []
aggregations_on_main = []
sql_samples = 0
aggregation_samples = 0
for row in root.iter("row"):
    thread = row.find("thread")
    stack = row.find("backtrace")
    if thread is None or stack is None:
        continue
    name = resolve(thread).get("fmt", "unknown")
    threads[name] += 1
    frames = [resolve(frame).get("name", "") for frame in resolve(stack).iter("frame")]
    sql = any("GRDBLedgerStore.fetch" in frame or "GRDBLedgerStore.snapshot(in:" in frame for frame in frames)
    aggregation = any("LedgerCalculator.statistics" in frame or "HistoryQueries.statistics" in frame or "HistoryQueries.filtered" in frame for frame in frames)
    sql_samples += sql
    aggregation_samples += aggregation
    if "main" in name.lower():
        if sql:
            sql_on_main.append(frames)
        if aggregation:
            aggregations_on_main.append(frames)
result = {"raw_export": str(args.input), "sampled_threads": dict(threads),
          "sql_decode_samples": sql_samples, "aggregation_samples": aggregation_samples,
          "sql_decode_main_samples": len(sql_on_main), "aggregation_main_samples": len(aggregations_on_main),
          "interpretation": "Sampled call stacks only; absence of a sample is not an absolute guarantee. No FPS inferred."}
args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
print(json.dumps(result, ensure_ascii=False, indent=2))

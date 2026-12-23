"use strict";
const { readFileSync } = require("node:fs");

function groupKey(e) {
  return `${e.precise ? "precise" : "discrete"}:${e.modifiers}:${e.phase}:${e.momentum}`;
}

// AppKit 原生位移只能与同一精度与相位分组的数据比较。
function summarizeNative(events) {
  if (!Array.isArray(events) || events.length > 1000) throw new Error("Expected at most 1,000 native wheel events");
  const rows = new Map();
  const validMask = (value, max) => Number.isInteger(value) && value >= 0 && value <= max;
  let previous = 0;
  for (const e of events) {
    if (!e || !Number.isFinite(e.tMs) || e.tMs < previous || e.tMs > 15000 ||
        !Number.isFinite(e.x) || !Number.isFinite(e.y) || typeof e.precise !== "boolean" ||
        !validMask(e.phase,255) || !validMask(e.momentum,255) || !validMask(e.modifiers,15)) {
      throw new Error("Invalid native wheel event or timestamp");
    }
    previous = e.tMs;
    const key = groupKey(e);
    const row = rows.get(key) ?? { x:0, y:0, absX:0, absY:0, count:0, bothAxes:0 };
    row.x += e.x;
    row.y += e.y;
    row.absX += Math.abs(e.x);
    row.absY += Math.abs(e.y);
    if (e.x !== 0 && e.y !== 0) row.bothAxes++;
    row.count++;
    rows.set(key,row);
  }
  return Object.fromEntries([...rows].sort());
}

// 保留真实相位顺序，不让聚合总量掩盖惯性先于直接滚动等问题。
function phaseTimeline(events) {
  const runs = [];
  const base = events[0]?.tMs ?? 0;
  const gaps = [];
  let last;
  for (const event of events) {
    const key = groupKey(event);
    let run = runs.at(-1);
    if (last !== undefined) gaps.push(event.tMs - last);
    if (!run || run.key !== key) {
      run = { key, startMs: event.tMs - base, spanMs: 0, count: 0 };
      runs.push(run);
    }
    run.spanMs = (event.tMs - base) - run.startMs;
    run.count++;
    last = event.tMs;
  }
  gaps.sort((a,b)=>a-b);
  const percentile = fraction => gaps.length ? gaps[Math.ceil(gaps.length*fraction)-1] : null;
  return { runs, p50Ms: percentile(0.5), p95Ms: percentile(0.95) };
}

function compareNative(reference, candidate) {
  const left = summarizeNative(reference), right = summarizeNative(candidate);
  const keys = [...new Set([...Object.keys(left), ...Object.keys(right)])].sort();
  const delta = Object.fromEntries(keys.map(key=>{
    const l = left[key], r = right[key];
    const fields = ["x","y","absX","absY","count","bothAxes"];
    return [key,{
      presentIn: l && r ? "both" : l ? "reference_only" : "candidate_only",
      ...Object.fromEntries(fields.map(field=>[field,(r?.[field] ?? 0)-(l?.[field] ?? 0)]))
    }];
  }));
  const referenceTimeline = phaseTimeline(reference);
  const candidateTimeline = phaseTimeline(candidate);
  const expected = referenceTimeline.runs;
  const actual = candidateTimeline.runs;
  let firstMismatch = null;
  for (let i = 0; i < Math.max(expected.length, actual.length); i++) {
    if (expected[i]?.key !== actual[i]?.key) {
      firstMismatch = {runIndex:i, reference:expected[i]?.key ?? null, candidate:actual[i]?.key ?? null};
      break;
    }
  }
  return {left,right,delta, timeline:{reference:referenceTimeline,candidate:candidateTimeline,firstMismatch}};
}

module.exports = {summarizeNative,compareNative};
if (require.main === module) {
  try {
    const files = process.argv.slice(2);
    if (files.length !== 1 && files.length !== 2) throw new Error("Usage: node native-trace.cjs reference.json [candidate.json]");
    const parse = path => JSON.parse(readFileSync(path,"utf8"));
    console.log(JSON.stringify(files.length === 1 ? summarizeNative(parse(files[0])) : compareNative(...files.map(parse)),null,2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

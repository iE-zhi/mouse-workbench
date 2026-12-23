"use strict";
const { readFileSync } = require("node:fs");

// 同一分组内记录方向和间隔；不把空闲间隔计为真实设备延迟。
function wheelSignature(events) {
  const changes = {x:0,y:0}, distance = {x:0,y:0};
  const previousSign = {x:0,y:0}, intervals = [];
  let previousTime = null;
  for (const event of events) {
    if (previousTime !== null) intervals.push(event.t - previousTime);
    previousTime = event.t;
    for (const axis of ["x","y"]) {
      const sign = Math.sign(event[axis]);
      distance[axis] += Math.abs(event[axis]);
      if (!sign) continue;
      if (previousSign[axis] && previousSign[axis] !== sign) changes[axis]++;
      previousSign[axis] = sign;
    }
  }
  intervals.sort((a,b)=>a-b);
  const percentile = p => intervals.length ? intervals[Math.ceil(p * intervals.length)-1] : null;
  return {distance,changes,intervalP50Ms:percentile(.5),intervalP95Ms:percentile(.95)};
}

function summarize(sample) {
  if (sample?.schema !== 1 || !Array.isArray(sample.events) || sample.events.length > 1000) {
    throw new Error("Expected schema 1 input sample with at most 1,000 events");
  }
  const wheel = new Map(), groups = new Map(), pointer = {}, buttonSequence = [];
  let prev = 0, first, last;
  for (const e of sample.events) {
    if (!Number.isFinite(e.t) || e.t < prev || e.t > 15000 || !Number.isInteger(e.mods) || ![0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15].includes(e.mods)) {
      throw new Error("Invalid input timestamp or modifier combination");
    }
    prev = e.t;
    if (e.kind === "wheel") {
      if (!Number.isFinite(e.x) || !Number.isFinite(e.y) || ![0,1,2].includes(e.mode)) throw new Error("Invalid wheel delta");
      first ??= e.t; last = e.t;
      const key = `${e.mode}:${e.mods}`;
      const w = wheel.get(key) ?? {x:0,y:0,count:0};
      w.x += e.x;
      w.y += e.y;
      w.count++;
      wheel.set(key,w);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(e);
    } else if (["pointerdown","pointerup","pointermove","pointercancel"].includes(e.kind)) {
      if (!Number.isInteger(e.button) || e.button < -1 || e.button > 31) throw new Error("Invalid pointer button");
      pointer[e.kind] = (pointer[e.kind] ?? 0) + 1;
      if (e.kind === "pointerdown" || e.kind === "pointerup") buttonSequence.push(`${e.kind}:${e.button}:${e.mods}`);
    } else {
      throw new Error("Unexpected event type");
    }
  }
  return {wheel:Object.fromEntries([...wheel].sort()), wheelSignature:Object.fromEntries([...groups].sort().map(([key,events])=>[key,wheelSignature(events)])), wheelSpanMs: first === undefined ? null : last - first, pointer, buttonSequence};
}

function compare(a, b) {
  const left = summarize(a), right = summarize(b);
  const wheel = Object.fromEntries([...new Set([...Object.keys(left.wheel),...Object.keys(right.wheel)])].sort().map(key=>{
    const l = left.wheel[key] ?? {x:0,y:0,count:0}, r = right.wheel[key] ?? {x:0,y:0,count:0};
    return [key,{x:r.x-l.x,y:r.y-l.y,count:r.count-l.count}];
  }));
  const signature = Object.fromEntries(Object.keys(wheel).map(key=>{
    const l = left.wheelSignature[key], r = right.wheelSignature[key];
    const duration = field => l?.[field] == null || r?.[field] == null ? null : r[field]-l[field];
    return [key,{
      distance:{x:(r?.distance.x ?? 0)-(l?.distance.x ?? 0),y:(r?.distance.y ?? 0)-(l?.distance.y ?? 0)},
      changes:{x:(r?.changes.x ?? 0)-(l?.changes.x ?? 0),y:(r?.changes.y ?? 0)-(l?.changes.y ?? 0)},
      intervalP50Ms:duration("intervalP50Ms"),intervalP95Ms:duration("intervalP95Ms")
    }];
  }));
  return {left,right,delta:{wheel,wheelSignature:signature,
    wheelSpanMs:left.wheelSpanMs === null || right.wheelSpanMs === null ? null : right.wheelSpanMs-left.wheelSpanMs,
    sameButtonSequence: JSON.stringify(left.buttonSequence) === JSON.stringify(right.buttonSequence)}};
}

module.exports = {summarize,compare};
if (require.main === module) {
  const files = process.argv.slice(2);
  try {
    if (files.length !== 1 && files.length !== 2) throw new Error("Usage: node trace.cjs baseline.json [candidate.json]");
    const rows = files.map(path => JSON.parse(readFileSync(path, "utf8")));
    console.log(JSON.stringify(rows.length === 1 ? summarize(rows[0]) : compare(...rows),null,2));
  } catch (e) {
    console.error(e.message);
    process.exitCode = 1;
  }
}

"use strict";
const test = require("node:test"), assert = require("node:assert/strict");
const { summarizeNative, compareNative } = require("./native-trace.cjs");
const row = (tMs,x,y,extras={}) => ({tMs,x,y,precise:true,phase:4,momentum:0,modifiers:0,...extras});

test("equal visible totals do not hide phase or precision changes",()=>{
  const a = [row(0,1,2),row(5,1,2,{phase:0,momentum:4})];
  const b = [row(0,2,4,{precise:false,phase:0,momentum:0})];
  const {delta} = compareNative(a,b);
  assert.equal(delta["precise:0:0:4"].presentIn,"reference_only");
  assert.equal(delta["discrete:0:0:0"].presentIn,"candidate_only");
});
test("reports a lost opposite-axis component for mixed wheel events",()=>{
  const {delta} = compareNative([row(0,7,3)],[row(0,7,0)]);
  assert.deepEqual(delta["precise:0:4:0"],{
    presentIn:"both",x:0,y:-3,absX:0,absY:-3,count:0,bothAxes:-1
  });
});
test("rejects browser schema, invalid flags and out of order timestamps",()=>{
  assert.throws(()=>summarizeNative({schema:1,events:[]}));
  assert.throws(()=>summarizeNative([row(0,0,1,{modifiers:16})]));
  assert.throws(()=>summarizeNative([row(10,0,1),row(9,0,1)]));
});

test("identical native aggregates still expose swapped direct and momentum phases",()=>{
  const a = [row(25,0,1),row(29,0,1),row(39,0,1,{phase:0,momentum:4})];
  const b = [row(100,0,1,{phase:0,momentum:4}),row(114,0,1),row(133,0,1)];
  const {left,right,timeline} = compareNative(a,b);
  assert.deepEqual(left,right);
  assert.deepEqual(timeline.firstMismatch,{runIndex:0,reference:"precise:0:4:0",candidate:"precise:0:0:4"});
  assert.deepEqual(timeline.reference.runs[1],{key:"precise:0:0:4",startMs:14,spanMs:0,count:1});
  assert.equal(timeline.reference.p50Ms,4);
  assert.equal(timeline.reference.p95Ms,10);
  assert.equal(timeline.candidate.p95Ms,19);
});

test("one event does not imply an interval or phase mismatch",()=>{
  const {timeline} = compareNative([row(0,0,1)],[row(30,0,1)]);
  assert.equal(timeline.firstMismatch,null);
  assert.equal(timeline.reference.p50Ms,null);
  assert.equal(timeline.candidate.p95Ms,null);
});

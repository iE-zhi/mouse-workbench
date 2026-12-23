"use strict";
const test=require("node:test"), assert=require("node:assert/strict");
const {summarizeButtons,compareButtons}=require("./native-buttons.cjs");
const row=(tMs,edge,button=3)=>({tMs,edge,button,modifiers:0,clickCount:1});

test("native button comparison spots missing down despite receiving up",()=>{
  const report=compareButtons([row(10,"down"),row(120,"up")],[row(120,"up")]);
  assert.equal(report.firstMismatch.index,0);
  assert.deepEqual(report.left.holds,[{button:3,durationMs:110}]);
  assert.equal(report.right.unmatched[0].reason,"up_without_down");
});
test("pairs overlapping buttons independently and rejects wheel data",()=>{
  const result=summarizeButtons([row(0,"down"),row(5,"down",4),row(6,"drag"),row(10,"up",4),row(20,"up")]);
  assert.deepEqual(result.holds,[{button:4,durationMs:5},{button:3,durationMs:20}]);
  assert.deepEqual(result.unmatched,[]);
  assert.throws(()=>summarizeButtons([{tMs:0,x:0,y:1}]));
});

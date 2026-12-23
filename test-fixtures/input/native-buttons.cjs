"use strict";
const {readFileSync} = require("node:fs");

// 检查窗口内实际收到的按钮边沿；首个抬起没有按下也可能只是越出采样区。
function summarizeButtons(events) {
  if (!Array.isArray(events) || events.length > 1000) throw Error("Expected at most 1,000 button events");
  const down = new Map(), sequence = [], unmatched = [], holds = [];
  let previous = 0;
  for (const [index,e] of events.entries()) {
    if (!e || !Number.isFinite(e.tMs) || e.tMs < previous || e.tMs > 15000 ||
        !Number.isInteger(e.button) || e.button < 0 || e.button > 7 ||
        !["down","drag","up"].includes(e.edge) ||
        !Number.isInteger(e.modifiers) || e.modifiers < 0 || e.modifiers > 15 ||
        !Number.isInteger(e.clickCount) || e.clickCount < 0) throw Error("Invalid native button event");
    previous = e.tMs;
    sequence.push(`${e.button}:${e.edge}:${e.modifiers}:${e.clickCount}`);
    if (e.edge === "down") {
      if (down.has(e.button)) unmatched.push({index,button:e.button,reason:"repeated_down"});
      down.set(e.button,{index,time:e.tMs});
    } else if (e.edge === "up") {
      const origin = down.get(e.button);
      if (origin) holds.push({button:e.button,durationMs:e.tMs-origin.time});
      else unmatched.push({index,button:e.button,reason:"up_without_down"});
      down.delete(e.button);
    }
  }
  for (const [button,origin] of down) unmatched.push({index:origin.index,button,reason:"down_without_up"});
  return {sequence,unmatched,holds};
}

function compareButtons(reference,candidate) {
  const left = summarizeButtons(reference), right = summarizeButtons(candidate);
  let firstMismatch = null;
  for (let i=0;i<Math.max(left.sequence.length,right.sequence.length);i++) {
    if (left.sequence[i] !== right.sequence[i]) {
      firstMismatch={index:i,reference:left.sequence[i]??null,candidate:right.sequence[i]??null};
      break;
    }
  }
  return {left,right,firstMismatch};
}

module.exports={summarizeButtons,compareButtons};
if (require.main === module) {
  try {
    const paths=process.argv.slice(2);
    if (paths.length!==2) throw Error("Usage: node native-buttons.cjs reference.json candidate.json");
    const args=paths.map(path=>JSON.parse(readFileSync(path,"utf8")));
    console.log(JSON.stringify(compareButtons(...args),null,2));
  } catch (err) {
    console.error(err.message);
    process.exitCode=1;
  }
}

"use strict";
const {readFileSync,lstatSync} = require("node:fs");
const {dirname,join} = require("node:path");
const {compareNative} = require("./native-trace.cjs");
const {compareButtons} = require("./native-buttons.cjs");

function compareBatch(manifest,read) {
  if (!manifest || manifest.referenceVersion!=="1.7.9171" ||
      !Array.isArray(manifest.cases) || manifest.cases.length===0 || manifest.cases.length>64) {
    throw Error("Expected BetterMouse 1.7.9171 and 1–64 cases");
  }
  const ids=new Set();
  const cases=manifest.cases.map(row=>{
    if (!row || typeof row.id!=="string" || !/^[a-z0-9_-]{1,64}$/.test(row.id) || ids.has(row.id) ||
        !["wheel","button"].includes(row.kind)) throw Error("Invalid or duplicate case");
    ids.add(row.id);
    const paths=[row.reference,row.candidate];
    if (paths.some(path=>path!==null &&
        (typeof path!=="string" || !/^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,119}\.json$/.test(path)))) {
      throw Error("Samples must be JSON filenames in the manifest folder, or null");
    }
    const missingSides=[];
    const sides=["reference","candidate"];
    const [left,right]=paths.map((path,index)=>{
      if (path!==null) {
        try { return read(path); }
        catch (error) { if (error?.code!=="ENOENT") throw error; }
      }
      missingSides.push(sides[index]);
      return null;
    });
    if (missingSides.length) return {id:row.id,state:"missing_sample",missingSides};
    if (!Array.isArray(left) || !Array.isArray(right)) throw Error("Expected native sample arrays");
    if (!left.length || !right.length) return {id:row.id,state:"empty_sample"};
    const observed=row.kind==="wheel"?compareNative(left,right):compareButtons(left,right);
    const different=row.kind==="wheel"
      ? observed.timeline.firstMismatch!==null || Object.values(observed.delta).some(delta =>
          delta.presentIn!=="both" || ["x","y","absX","absY","count","bothAxes"].some(key=>delta[key]!==0))
      : observed.firstMismatch!==null ||
        observed.left.unmatched.length>0 || observed.right.unmatched.length>0;
    return {id:row.id,state:different?"observed_difference":"same_structure",observed};
  });
  return {referenceVersion:manifest.referenceVersion, parityVerified:false, cases};
}

function readJson(path) {
  const info=lstatSync(path);
  if (!info.isFile() || info.size>512*1024) throw Error("Expected regular JSON file no larger than 512 KiB");
  return JSON.parse(readFileSync(path,"utf8"));
}

module.exports={compareBatch};
if (require.main===module) {
  try {
    if (process.argv.length!==3) throw Error("Usage: node native-batch.cjs manifest.json");
    const path=process.argv[2];
    console.log(JSON.stringify(compareBatch(readJson(path),name=>readJson(join(dirname(path),name))),null,2));
  } catch (error) {
    console.error(error.message);
    process.exitCode=1;
  }
}

import {start,STACK,G} from "./lib.mts"; import fs from "node:fs";
const {b,p}=await start({wait:6000});
const inv=JSON.parse(fs.readFileSync(G+"/inv.json","utf8"));
const ses=STACK==="new"?"n-t0000000":(JSON.parse(fs.readFileSync(G+"/day-d-legacy.json","utf8")).net.map((x:any)=>x[1].match(/sess-\w+/)?.[0]).find(Boolean));
const src=fs.readFileSync(process.env.G+"/probe.js","utf8");
const W=process.argv[2]==="w";
const r=await p.evaluate(`(async()=>{const INV=${JSON.stringify({routes:inv.routes})},SESSION=${JSON.stringify(ses)},WRITES=${W};${src}})()`);
fs.writeFileSync(`${G}/probe-${STACK}${W?"-w":""}.json`,r as string); console.log("ok",Object.keys(JSON.parse(r as string)).length); await b.close();

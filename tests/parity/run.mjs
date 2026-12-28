import {serve} from "./replay.mjs";
const [old,next,out]=process.argv.slice(2);
const pages=[serve(old,false),serve(next,true)];
const child=Bun.spawn(["node","tests/parity/screens.mjs",out,...pages.map(p=>String(p.url))],{stdout:"inherit",stderr:"inherit"});
process.exit(await child.exited);

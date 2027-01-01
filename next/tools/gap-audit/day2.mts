import {start,shot,ids,STACK,G} from "./lib.mts"; import fs from "node:fs";
const tag=process.argv[2]??"e", phone=tag.includes("p"), light=tag.endsWith("l");
const o:any={colorScheme:light?"light":"dark"}; if(phone)Object.assign(o,{viewport:{width:390,height:844},deviceScaleFactor:2,isMobile:true,hasTouch:true});
const {b,c,p,net,err,ws}=await start(o); const out:any={};
let n=0;
async function step(name:string,f:()=>Promise<any>,wait=1500){ let e=""; try{await f()}catch(x){e=String(x).split("\n")[0].slice(0,160)}
 await p.waitForTimeout(wait); const k=String(++n).padStart(2,"0")+"-"+name;
 await shot(p,tag+"-"+k).catch(()=>{}); out[k]={e,ids:await ids(p),text:await p.evaluate(()=>document.body.innerText.slice(0,20000))}; console.log(k,e);}
const key=(k:string)=>p.keyboard.press(k); const type=(t:string)=>p.keyboard.type(t,{delay:5});
const btn=(r:RegExp)=>p.getByRole("button",{name:r}).first();
if(STACK==="legacy")await btn(/Not now/).click({timeout:5000}).catch(()=>{});
const ed=()=>p.locator(".cm-content,[contenteditable=true]").last();
async function send(t:string){await ed().click({timeout:5000});await key("Escape");await key("i");await type(t);await key("Control+Enter");await p.waitForTimeout(700);if(await p.getByText("Save to Draft").count())await key("Enter")}

const esc=async()=>{for(let i=0;i<4;i++){await key("Escape");await p.waitForTimeout(120)}};
const conv=async()=>{await esc();await key("Control+l");await p.waitForTimeout(300)};
const sp=async(...k:string[])=>{await esc();await key("Space");for(const x of k){await p.waitForTimeout(150);await key(x)}};
await step("open",async()=>{if(STACK==="new")await p.getByText("Please work on module 0").first().click({timeout:5000});else {await p.getByText(/New session/).first().click({timeout:5000});await key("Control+.");await p.waitForTimeout(500);await key("Control+.")}},5000);
await step("kinds",()=>send("kinds please"),14000);
await step("hello",()=>send("hello again"),7000);
await step("gg",async()=>{await conv();await key("g");await key("g")},2500);
await step("G",async()=>{await key("Shift+G")},1500);
await step("k-k",async()=>{await key("k");await key("k")},800);
await step("keys",async()=>{await key("?")},1000);
await step("explore",async()=>{await conv();await key("v")},2500);
await step("explore-off",async()=>{await key("v")},800);
await step("branches",async()=>{await conv();await key("t")},1800);
await step("tool-open",async()=>{await esc();await p.getByText("KIND-other").last().click({timeout:3000})},1200);
await step("group-open",async()=>{await p.getByText("KIND-toolresult").last().click({timeout:3000})},1200);
await step("draft-saved",async()=>{await esc();await ed().click();await key("Escape");await key("i");await type("keep this for later");await key("Control+s")},1800);
await step("drafts",async()=>{await sp("d")},1500);
await step("runconfig",async()=>{await sp("t","r")},2500);
await step("usage",async()=>{await sp("t","u")},3000);
await step("plan",async()=>{await sp("l")},1200);
await step("newtab",async()=>{await sp("w","n")},2000);
await step("files",async()=>{await sp("v")},3000);
await step("ext",async()=>{await sp("x")},2500);
await step("bg",async()=>{await sp("g")},1500);
await step("peek",async()=>{await esc();await key("Control+h");await p.waitForTimeout(200);await key("Control+h");await key("g");await key("h")},1800);
await step("rowmenu",async()=>{await esc();await p.getByText(STACK==="new"?"Please work on module 0":/New session 1/).first().click({button:"right",timeout:3000})},1200);
await step("search",async()=>{await esc();await key("Control+Shift+P");await type("KIND")},2500);
await step("slash",async()=>{await esc();await ed().click({timeout:4000});await key("Escape");await key("i");await type("/")},1500);
await step("at",async()=>{await key("Backspace");await type("@re")},2000);
await step("offline",async()=>{await key("Backspace");await key("Backspace");await key("Backspace");await esc();await c.setOffline(true)},6000);
await step("online",async()=>{await c.setOffline(false)},7000);
await step("reload",async()=>{await p.reload({waitUntil:"domcontentloaded"})},8000);
for(const n of ["4","5","6","7","8","9","0","3","2"]) await step("set-"+n,async()=>{await sp(",");await p.waitForTimeout(1500);await key(n)},2200);
fs.writeFileSync(`${G}/day-${tag}-${STACK}.json`,JSON.stringify({out,net,err,ws},null,1)); await b.close();

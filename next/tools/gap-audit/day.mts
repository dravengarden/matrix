import {start,shot,ids,STACK,G} from "./lib.mts"; import fs from "node:fs";
const tag=process.argv[2]??"d", phone=tag.startsWith("p"), light=tag.endsWith("l");
const o:any={colorScheme:light?"light":"dark"}; if(phone)Object.assign(o,{viewport:{width:390,height:844},deviceScaleFactor:2,isMobile:true,hasTouch:true});
const {b,p,net,err,ws}=await start(o); const out:any={};
let n=0;
async function step(name:string,f:()=>Promise<any>,wait=1500){ let e=""; try{await f()}catch(x){e=String(x).split("\n")[0].slice(0,160)}
 await p.waitForTimeout(wait); const k=String(++n).padStart(2,"0")+"-"+name;
 await shot(p,tag+"-"+k).catch(()=>{}); out[k]={e,ids:await ids(p),text:await p.evaluate(()=>document.body.innerText.slice(0,20000))}; console.log(k,e);}
const key=(k:string)=>p.keyboard.press(k); const type=(t:string)=>p.keyboard.type(t,{delay:5});
const btn=(r:RegExp)=>p.getByRole("button",{name:r}).first();
if(STACK==="legacy")await btn(/Not now/).click({timeout:5000}).catch(()=>{});
const ed=()=>p.locator(".cm-content,[contenteditable=true]").last();
async function send(t:string){await ed().click({timeout:5000});await key("Escape");await key("i");await type(t);await key("Control+Enter");await p.waitForTimeout(700);if(await p.getByText("Save to Draft").count())await key("Enter")}
await step("create-form",async()=>{await btn(/New session/).click({timeout:5000})},2500);
await step("created",async()=>{if(STACK==="legacy")await btn(/^Start/).click({timeout:5000});else{await key("Escape");await key("Escape");await p.waitForTimeout(500);await p.getByText("Please work on module 0").first().click({timeout:5000})}},9000);
await step("hello",()=>send("hello there"),9000);
await step("kinds",()=>send("kinds please"),14000);
await step("top",async()=>{await key("Escape");await key("Control+l");await p.waitForTimeout(300);await key("g");await key("g")});
await step("running",()=>send("long stream"),4000);
await step("queued",()=>send("second message waits"),2500);
await step("queue-panel",async()=>{await key("Escape");await key("Space");await key("q")},1500);
await step("stop",async()=>{await key("Escape");await key("Control+.")},4000);
await step("after-stop",async()=>{},6000);
await step("leader",async()=>{await key("Escape");await key("Space")},1200);
await step("leader-t",async()=>{await key("t")},1000);
await step("palette",async()=>{await key("Escape");await key("Escape");await key("Control+Shift+P")},1500);
await step("info",async()=>{await key("Escape");await key("Escape");await key("Space");await key("t");await key("i")},2500);
await step("row-menu",async()=>{await key("Escape");await key("Escape");await p.locator("[data-session-id],[data-session-row],[data-sidebar-row]").first().click({button:"right",timeout:4000})},1500);
await step("settings",async()=>{await key("Escape");await key("Escape");await key("Space");await key(",")},3000);
fs.writeFileSync(`${G}/day-${tag}-${STACK}.json`,JSON.stringify({out,net,err,ws},null,1)); await b.close();

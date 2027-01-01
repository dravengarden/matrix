import {start,shot,ids,STACK,G} from "./lib.mts"; import fs from "node:fs";
const tag=process.argv[2]??"p"; const {b,c,p,err}=await start({viewport:{width:390,height:844},deviceScaleFactor:2,isMobile:true,hasTouch:true,colorScheme:tag.endsWith("l")?"light":"dark"}); const out:any={}; let n=0;
await p.getByText("Not now").click({timeout:3000}).catch(()=>{});
async function step(name:string,f:()=>Promise<any>,wait=1500){let e="";try{await f()}catch(x){e=String(x).split("\n")[0].slice(0,120)}await p.waitForTimeout(wait);const k=String(++n).padStart(2,"0")+"-"+name;await shot(p,tag+"-"+k).catch(()=>{});out[k]={e,ids:await ids(p),text:await p.evaluate(()=>document.body.innerText.slice(0,9000))};console.log(k,e)}
const name=STACK==="new"?"Please work on module 0":/New session 1/;
const cdp=await c.newCDPSession(p);
async function swipe(x1:number,y1:number,x2:number,y2:number){await cdp.send("Input.dispatchTouchEvent",{type:"touchStart",touchPoints:[{x:x1,y:y1}]});for(let i=1;i<=10;i++){await cdp.send("Input.dispatchTouchEvent",{type:"touchMove",touchPoints:[{x:x1+(x2-x1)*i/10,y:y1+(y2-y1)*i/10}]});await p.waitForTimeout(16)}await cdp.send("Input.dispatchTouchEvent",{type:"touchEnd",touchPoints:[]})}
await step("first",async()=>{},1000);
await step("open",async()=>{await p.getByText(name).first().tap({timeout:4000})},4000);
await step("swipe-right",async()=>{await swipe(5,400,330,400)},1500);
await step("swipe-left",async()=>{await swipe(370,400,40,400)},1500);
await step("scroll",async()=>{await swipe(200,300,200,700)},1000);
await step("composer",async()=>{await p.locator("[contenteditable=true],textarea").last().tap({timeout:4000})},1500);
await step("type",async()=>{await p.keyboard.type("from the phone")},800);
await step("send",async()=>{await p.getByRole("button",{name:/^Send/}).first().tap({timeout:4000})},7000);
await step("longpress",async()=>{const x=await p.getByText("from the phone").last().boundingBox();await cdp.send("Input.dispatchTouchEvent",{type:"touchStart",touchPoints:[{x:x!.x+10,y:x!.y+8}]});await p.waitForTimeout(800);await cdp.send("Input.dispatchTouchEvent",{type:"touchEnd",touchPoints:[]})},1200);
await step("sheet",async()=>{await p.keyboard.press("Escape");await p.getByRole("button",{name:/settings|configuration|options/i}).last().tap({timeout:4000})},2000);
fs.writeFileSync(`${G}/day-${tag}-${STACK}.json`,JSON.stringify({out,err})); await b.close();

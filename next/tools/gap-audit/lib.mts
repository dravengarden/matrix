import {createRequire} from "node:module"; import fs from "node:fs";
const {chromium}=createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT+"/")("playwright");
export const G=process.env.G!, STACK=process.env.STACK!;
const L=STACK==="legacy"?JSON.parse(fs.readFileSync(G+"/legacy/ready","utf8")):null;
export const origin=L?L.origin:"https://service.invalid", ready:any=L;
export async function open(o:any={}){
 const b=await chromium.launch({headless:true,args:["--host-resolver-rules=MAP service.invalid 127.0.0.2","--no-sandbox","--ignore-certificate-errors"]});
 const c=await b.newContext({viewport:{width:1440,height:900},ignoreHTTPSErrors:true,colorScheme:"dark",...o});
 if(L){await c.addCookies(Object.entries(L.cookies).map(([name,value]:any)=>({name,value,url:origin,secure:true,httpOnly:true})))}
 else await c.addCookies([{name:"__Host-session",value:"synthetic",url:origin,secure:true,httpOnly:true}]);
 const p=await c.newPage(); const net:any[]=[],ws:any[]=[],err:string[]=[];
 p.on("response",(r:any)=>{const u=new URL(r.url());if(/^\/(api|v1|auth)/.test(u.pathname))net.push([r.request().method(),u.pathname,r.status()])});
 p.on("websocket",(w:any)=>{w.on("framereceived",(f:any)=>ws.push(["in",String(f.payload).slice(0,400)]));w.on("framesent",(f:any)=>ws.push(["out",String(f.payload).slice(0,400)]))});
 p.on("pageerror",(e:any)=>err.push(String(e).slice(0,300)));
 return {b,c,p,net,ws,err};
}
export async function start(o:any={},path="/"){
 const r=await open(o); const {p}=r; await p.goto(origin+"/",{waitUntil:"domcontentloaded"});
 if(L){await p.getByRole("button",{name:/sign in/i}).first().waitFor({timeout:20000});
  const f=p.locator("input"); const n=await f.count(); if(n>1){await f.nth(0).fill(L.account);await f.nth(1).fill(L.password)}else if(n) await f.nth(0).fill(L.password);
  await p.getByRole("button",{name:/sign in/i}).first().click(); await p.waitForTimeout(4000)}
 if(path!=="/") await p.goto(origin+path,{waitUntil:"domcontentloaded"});
 await p.waitForTimeout(o.wait??7000); return r;
}
export const shot=(p:any,n:string)=>{fs.mkdirSync(G+"/shots",{recursive:true});return p.screenshot({path:`${G}/shots/${n}-${STACK}.png`})};
export const ids=(p:any)=>p.evaluate(()=>{const m:any={};for(const e of document.querySelectorAll("[data-testid],[aria-label],button")as any){if(!e.getClientRects().length)continue;const k=e.dataset.testid?"#"+e.dataset.testid:(e.getAttribute("aria-label")||e.textContent||"").trim().slice(0,60);if(k)m[k]=(m[k]||0)+1}return m});

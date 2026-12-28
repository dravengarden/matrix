import {createRequire} from "node:module";
import {mkdirSync} from "node:fs";
import {join} from "node:path";
const {chromium,webkit}=createRequire(import.meta.url)(process.env.MATRIX_VISUAL_PLAYWRIGHT+"/playwright");
const [out,...urls]=process.argv.slice(2);
mkdirSync(out,{recursive:true});
let failed=false;
const settings=["appearance","editor","notifications","agent","providers","machines","info","observability","upgrades","account"];
const screens=["conversation","markdown","approval","question","long","running","error","notices","sessions","session-menu","create","composer","file","review","settings",...settings.map(s=>"settings-"+s),"slow","update","offline"];
const ids=new Set(["markdown","approval","question","long","running","error","notices"]);
async function capture(browser,phone,theme,i,screen){
 const prefix=[phone?"phone":"desktop",theme,screen].join("-");
 const base=join(out,prefix+(i?"-new":"-old"));
 const viewport=phone?{width:402,height:874}:{width:1440,height:900};
 const context=await browser.newContext({viewport,isMobile:phone,hasTouch:phone,colorScheme:theme,reducedMotion:"reduce",timezoneId:"UTC",locale:"en-US"});
 const page=await context.newPage();
 page.setDefaultTimeout(5000);
 const btn=name=>page.getByRole("button",{name}).filter({visible:true}).first();
 const visible=text=>page.getByText(text,{exact:true}).filter({visible:true}).first();
 const wait=ms=>page.waitForTimeout(ms);
 const shot=async(name=screen)=>{
 await wait(400);
 await page.evaluate(()=>document.fonts.ready);
 await page.screenshot({path:base.replace("-"+screen+"-","-"+name+"-")+".png",animations:"disabled",caret:"hide",style:"*{cursor:none!important}"});
 };
 try{
 page.on("pageerror",e=>console.warn(prefix,i,e.message.slice(0,130)));
 if(screen==="slow")await page.route("**/*",async r=>{await wait(150);await r.continue()});
 if(!i)await page.addInitScript(()=>{globalThis.CowboyDeviceProof={install(){},resetChallenge(){},proof:async()=>"fixture"}});
 await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
 await page.goto(urls[i]+"?session=n-"+(ids.has(screen)?screen:"recorded"));
 const ready=async()=>{await page.locator(phone?"textarea:visible":".cm-content:visible").first().waitFor();await wait(650)};
 await ready();
 if(screen==="offline"){await context.setOffline(true);await page.evaluate(()=>dispatchEvent(new Event("offline")));await wait(700)}
 if(screen==="update"){await page.reload();await ready()}
 if(["sessions","session-menu","create","settings"].includes(screen)||screen.startsWith("settings-")){
 if(phone)await btn("Open sessions").tap();
 if(screen==="session-menu"){
 if(phone)await page.locator('[aria-label="row actions n-markdown"]').tap();
 else await page.locator("[data-desktop-session-row]").nth(1).click({button:"right"});
 }
 if(screen==="create")await btn(phone?"Create":/^New session/i).click();
 if(screen.startsWith("settings")){
 await (phone?page.getByRole("button",{name:"Settings",exact:true}).last():page.locator("[data-desktop-global-action=settings]")).click();
 const attr=phone?"data-mobile-settings-route":"data-settings-section";
 await page.locator("["+attr+"]").first().waitFor();
 if(screen==="settings")console.log(prefix,i,await page.locator("["+attr+"]").evaluateAll((els,a)=>els.map(e=>e.getAttribute(a)),attr));
 else{
 const key=screen.slice(9);
 const target=page.locator("["+attr+'="'+(phone?key:settings.indexOf(key)+1)+'"]');
 if(await target.evaluate(e=>e.closest('[data-service-later],[disabled],[aria-disabled=true]')!==null))console.log(prefix,i,"held");
 else await target.click();
 }
 }
 }
 if(screen==="composer"){
 await shot("composer-closed");
 await page.locator(phone?"textarea:visible":".cm-content:visible").first().click();
 if(!phone)await page.keyboard.press("i");
 await page.keyboard.type("Check the next change");
 await shot("composer-open");
 await page.setViewportSize({...viewport,height:viewport.height-310});
 await shot("composer-keyboard");return;
 }
 if(screen==="file"||screen==="review"){
 await btn(phone?"Open code":/^New work tab/).click();
 if(screen==="file"){
 if(!phone)await visible("Artifacts").click();
 await wait(500);
 if(await btn("Open file tree sidebar").isVisible())await btn("Open file tree sidebar").click();
 await page.getByText("README.md",{exact:true}).filter({visible:true}).last().click();
 await page.getByRole("heading",{name:"Read this"}).first().waitFor();
 }else{
 if(phone)await btn("Git changes").click();
 else{await page.locator("[role=option],[role^=menuitem]").filter({hasText:"Code",visible:true}).first().click();await btn("Show the Navigator").click()}
 await visible("README.md").waitFor();
 }
 }
 await page.mouse.move(0,0);
 await shot();
 console.log(prefix,i,(await page.locator("body").innerText()).replaceAll("\n"," ").slice(-135));
 }catch(e){
 failed=true;console.error("FAIL",prefix,i,e.message.slice(0,280),(await page.locator("body").innerText()).slice(-350));
 await page.screenshot({path:base+"-failed.png"}).catch(()=>{});
 }finally{await context.close()}
}
for(const [engine,phone] of [[chromium,false],[webkit,true]]){
 const browser=await engine.launch();
 try{
 for(const screen of screens){
 const jobs=[];
 for(const theme of ["light","dark"])for(const i of [0,1])if(new RegExp(process.env.FILTER||".").test([phone?"phone":"desktop",theme,screen].join("-")))jobs.push(capture(browser,phone,theme,i,screen));
 await Promise.all(jobs);
 }
 }finally{await browser.close()}
}
if(failed)process.exitCode=1;

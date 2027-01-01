import {test} from "bun:test";
import {shown} from "../../gui/wire.ts";
test("prints where a notice says it comes from",()=>{
 const f=(prompt:string,t:string)=>({session:"n-a",position:5,prompt,frame:JSON.stringify({type:"runtime",frame:{type:"worker_event",session_id:"n-a",event:{event:"update",update:{sessionUpdate:"user_message_chunk",content:{type:"text",text:t}}}}})}) as any;
 const r:any=shown("n-a",f("notice:w-1","[Matrix] Session n-b finished the turn for your message agent-1: EndTurn."));
 console.log("WATCH NOTICE",JSON.stringify(r));
 const c:any=shown("n-a",f("notice:c-1","[Matrix] Managed call ..."),{entry:{prompt:"notice:c-1",text:"[Matrix] Managed call x finished",origin:{call:"c-1",child:"n-c"}} as any,href:"/s/n-c"});
 console.log("CALL NOTICE",JSON.stringify(c));
 console.log("PEER",JSON.stringify(shown("n-a",f("agent-1","do it"),undefined,true)));
});

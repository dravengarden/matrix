// A missing body or a non-text upload is a fixture failure, not a command.
export function textBody(body: unknown): string {
  if (typeof body !== "string") throw Error("Expected a text request body");
  return body;
}
export function objectValue(value: unknown): Record<string,unknown> {
  if (!record(value)) throw Error("Expected a JSON object");
  return value;
}
export function readObject(body: unknown): Record<string,unknown> {
  return objectValue(JSON.parse(textBody(body)));
}
import { record } from "../../crates/service/contract.generated.ts";

export function objects(value: unknown): Record<string,unknown>[] {
  if (!Array.isArray(value)) throw Error("Expected an array");
  return value.map(objectValue);
}
export function required<T>(value:T):NonNullable<T> {
  if (value == null) throw Error("Missing fixture value");
  return value;
}
export function requestBody(body:unknown): Record<string,unknown> & {tag:string;operation:string|undefined} {
  const data=readObject(body);
  const operation=data["operation"];
  return {...data,tag:textBody(data["tag"]),operation:operation===undefined?undefined:textBody(operation)};
}
export function readCommand(body:unknown):Record<string,unknown> & {tag:string;operation:string} {
  const data=readObject(body);
  return {...data,tag:textBody(data["tag"]),operation:textBody(data["operation"])};
}

export function invokeHook(value:unknown):void {
  if(typeof value !== "function") throw Error("Missing hook");
  Reflect.apply(value,undefined,[]);
}

export function fieldAt(value:unknown,...keys:(string|number)[]): unknown {
  for(const key of keys) {
    if(typeof key === "number"){
      if (!Array.isArray(value)) throw Error("Expected an array");
      const items:unknown[]=value;
      value=items[key];
    }else value=objectValue(value)[key];
  }
  return value;
}
export async function readJson(response:Response|undefined):Promise<unknown>{
  return required(response).json();
}
// Bun exposes asymmetric matchers as any. They belong in expectations only.
export function matcher(value:unknown):Record<string,unknown> {
  const isMatcher=(candidate:unknown):candidate is Record<string,unknown> =>
    typeof candidate==="object"&&candidate!==null;
  if(!isMatcher(value))throw Error("Missing asymmetric matcher");
  return value;
}

import { decodeSummary,decodeEvent,Refusal,type T_Summary,type T_Event } from "../../crates/service/contract.generated.ts";
export function readSummary(value:unknown):T_Summary {
  const summary=decodeSummary(value);
  if(summary instanceof Refusal)throw Error("Invalid fixture summary");
  return summary;
}
export function readFrame(value:unknown):T_Event {
  const row=decodeEvent(value);
  if(row instanceof Refusal)throw Error("Invalid fixture frame");
  return row;
}

interface Array<T> {
  length: number;
  [n: number]: T;
  map<U>(fn: (x: T, i: number) => U): U[];
  filter(fn: (x: T, i: number) => unknown): T[];
  [key: string]: any;
}
interface Promise<T> {
  then<U>(fn: (x: T) => U): Promise<U>;
}
interface String { [key: string]: any }
interface Object {}
interface Function {}
interface Boolean {}
interface Number {}
interface RegExp {}
interface CallableFunction {}
interface NewableFunction {}
interface IArguments {}
declare var Promise: any, Map: any, Set: any, JSON: any, Math: any, String: any, Object: any, Array: any;
type Predicate = string | string[] | {gte?:string,lte?:string} | {prefix:string} | {not:string};
type Page = {take?:number, source?:string, cursor?:string, explain?:true};
type Diff = Page & {diff:[string,string],where?:object,select?:string[]};
type Detail = {facet?:string,pointer?:string};
type Failure = {error?:string,suggested?:object,status?:number};
type MainMeta = {acceptedRev:number,mainRev:number,pushRev:number|null,sync:string};
type Explain = Failure & {index:string,cost:{kinds:string[],bytes:number,nodes:number,rows:number,cards:number,expanded:number,heavy:number,page:boolean},select:string[]|null};
type Slot<T> = T & Failure & {unchanged?:true,etag?:string,main?:MainMeta};
type Facet = Failure & {data:any,ref:string,facet:string,rev:string,view_rev:string,take?:number,next?:string};
type FindResult<Q,T> = Q extends {explain:true} ? Explain : Items<T>;
type GetResult<Q,T> = Q extends {explain:true} ? Explain : Q extends {facet:string} ? Facet : Q extends {ref:string[]} ? Slot<T>[] : Slot<T>;
type Items<T> = Failure & {items:T[],total:number,take:number,next?:string,refine:{[field:string]:[string,number][]},main?:MainMeta};
type Kind = keyof Registry;
type Ref = `${Kind}:${string}`;
type CardOf<R> = R extends `${infer K extends Kind}:${string}` ? Registry[K]["card"] : never;
interface Queries {
  query<K extends Kind, Q extends {from:K} & Registry[K]["find"]>(q: Q): Promise<FindResult<Q,Registry[K]["index"]>>;
  query<Q extends {ref:Ref|Ref[]} & Registry[Kind]["get"]>(q: Q): Promise<GetResult<Q,CardOf<Q["ref"] extends Ref[] ? Q["ref"][number] : Q["ref"]>>>;
  query(q: Diff & {kind:Kind}): Promise<any>;
  query(q: Detail & {describe:Kind | "domains"}): Promise<string>;
}

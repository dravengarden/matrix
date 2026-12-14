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
type Items<T> = {items:T[],total:number,next?:string,refine:object};
type Kind = keyof Registry;
type Ref = `${Kind}:${string}`;
type CardOf<R> = R extends `${infer K extends Kind}:${string}` ? Registry[K]["card"] : never;
interface Queries {
  query<K extends Kind>(q: {from:K} & Registry[K]["find"]): Promise<Items<Registry[K]["index"]>>;
  query<R extends Ref | Ref[]>(q: {ref:R} & Registry[Kind]["get"]): Promise<R extends Ref[] ? CardOf<R[number]>[] : CardOf<R>>;
  query(q: Diff & {kind:Kind}): Promise<any>;
  query(q: Detail & {describe:Kind | "domains"}): Promise<string>;
}

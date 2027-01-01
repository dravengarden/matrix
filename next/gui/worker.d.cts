// The two classic scripts precede web/public/sw.js in the same worker.
declare function pause(ms:number):Promise<void>;
declare function rollbackAttempts():Promise<number>;
declare function yieldLine():void;
declare function cachedShell():Promise<Response|undefined>;
declare function refreshShell(candidate?:Response):Promise<boolean>;
declare let shellRefresh:Promise<boolean>|undefined;
interface MatrixWorker extends ServiceWorkerGlobalScope {
  matrixOpening():Promise<boolean>;
  refreshAfterOpening():Promise<void>;
  matrixSeen:Response|undefined;
  matrixSee(response:Response):void;
  matrixHeld():Promise<Response|undefined>;
}

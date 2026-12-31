// One transaction allocates order across tabs. Resolve only after commit.
// Web Locks are per entry, never held across a whole session or across Stop.
const OPEN_MS = 5000;
/** Nothing is written before the database is open, so giving an open up loses
 *  nothing: the caller hears of it and the text stays with the person. A write
 *  that has begun has no limit, its end must be known. */
export function openWaiting(ms: number = OPEN_MS): Promise<IDBDatabase> {
  return new Promise((resolve,reject) => {
    const request = indexedDB.open("matrix-delivery",1);
    let late = false;
    const timer = setTimeout(() => {
      late = true;
      reject(new Error("The device storage does not answer."));
    }, ms);
    request.onupgradeneeded = () => {
      const table = request.result.createObjectStore("waiting",{autoIncrement:true});
      for (const name of ["lane","owner","id"]) table.createIndex(name,name,{unique:name==="id"});
    };
    request.onerror = () => { clearTimeout(timer); reject(request.error); };
    request.onsuccess = () => {
      clearTimeout(timer);
      if (late) request.result.close();
      else resolve(request.result);
    };
  });
}

export const stopKey = (...parts: unknown[]): string => "withdraw:" + JSON.stringify(parts);

export function addPrompt(s: IDBObjectStore, key: string, row: object, cancel: string): void {
  const stop = s.get(key);
  stop.onsuccess = () => {
    if (stop.result !== true) return void s.add(row);
    s.add({...row,refusal:{status:409,text:cancel}});
    s.delete(key);
  };
}

use super::*;
family!(
    "machines",
    ["machines.list", "machines.read"],
    |_: &Door| true,
    r#"
export type Selection = {path?:string;offset?:number;limit?:number;chars?:number;describe?:boolean};
export type Selected = {page:{path:string;kind:string;data:unknown;range:{offset:number;next:number|null;total:number}}};
// Omit path for top-level shape; JSON pointers for values; describe:true for shape.
// Objects/arrays offset/limit default50/max200; text offset/chars default1000/max4000 scalars.
// selection_too_large -> deeper path or describe:true (32KiB/page); no refresh.
export interface Cowboy{machines: {list(q?:{after?:string;limit?:number}):Promise<{machines:{id:string;name:string;status:string;connected:boolean;schedulable:boolean;health:unknown;capacity:unknown;active_sessions:number;resources:unknown;plugins:number;workspaces:number}[];next:string|null}>;//ID order,default20/max100
read(id:string,q?:Selection&{section?:"resources"|"plugins"|"workspaces"|"capabilities"}):Promise<Selected>}}
// active_sessions=workers; timestamped observations; absent=unknown.
"#
);
const MACHINE_SECTION: &str =
    "invalid_argument: section must be resources, plugins, workspaces or capabilities";

fn read(reader: &Reader, op: &str, args: &Value) -> Read {
    let rows = &reader.machines;
    match op {
        "machines.list" => {
            only_keys(args, &["after", "limit"])?;
            let limit = page_limit(args, 20, 100)?;
            let after = after_id(args)?;
            let mut rows: Vec<_> = rows
                .iter()
                .filter(|row| after.is_none_or(|a| row["id"].as_str().unwrap_or("") > a))
                .collect();
            rows.sort_by_key(|m| m["id"].as_str());
            let next = (rows.len() > limit).then(|| &rows[limit - 1]["id"]);
            let items=rows.into_iter().take(limit).map(|m|{
 let id=m["id"].as_str().unwrap_or("");
 let name=reader.door.sources.names["machines"][id].as_str().or(m["name"].as_str()).filter(|s|!s.is_empty()).unwrap_or(id);
 json!({"id":id,"name":name,"status":m["status"],"connected":m["connected"],"schedulable":m["schedulable"],"health":m["health"],"capacity":m["capacity"],"active_sessions":m["active_sessions"],"resources":m["resources"],"plugins":m["plugins"].as_array().map(Vec::len),"workspaces":m["workspaces"].as_array().map(Vec::len)})
 }).collect::<Vec<_>>();
            Ok(json!({"machines":items,"next":next}))
        }
        "machines.read" => {
            only_keys(
                args,
                &[
                    "id", "section", "path", "offset", "limit", "chars", "describe",
                ],
            )?;
            let id = arg_str(args, "id")?;
            let m = rows.iter().find(|m| m["id"] == id).ok_or("not_found")?;
            let section = match args.get("section") {
                None => "resources",
                Some(Value::String(s))
                    if matches!(
                        s.as_str(),
                        "resources" | "plugins" | "workspaces" | "capabilities"
                    ) =>
                {
                    s
                }
                _ => return Err(MACHINE_SECTION.into()),
            };
            Ok(json!({"machine":id,"section":section,"page":json_reads::select(&m[section],args)?}))
        }
        _ => Err("unknown_operation".into()),
    }
}

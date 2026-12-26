import {test} from "bun:test";
import {assert,assertEquals} from "../../../tools/test-assert.ts";
import fixture from "../../../contracts/frontend-performance-report.fixture.json";
import contract from "../../../contracts/frontend-performance-budgets.json";
import budgets from "../budgets";
import {run} from "./sample";
import {decodeCommand,decodeRatio,Refusal} from "../contract.generated";
import worker from "../worker";

const filters={operation:[],surface:[],engine:[],milestone:[],budget_status:[],build:[]};
const day=86_400_000;
const points=fixture.items.map(({observed_ms,attributes,metric,event})=>{
  const {platform,surface,engine,build,source,milestone,outcome,page,...batch}=attributes;
  const histogram=metric.histogram.dataPoints[0];
  assert(histogram!==undefined);
  return {at:observed_ms,labels:{platform,surface,engine,build,source,milestone,outcome,
    operation:event.includes("main_thread_stall")?"main_thread_stall":"session.switch"},
    buckets:histogram.bucketCounts.map(Number),delivery:{...batch,page:page.charCodeAt(0)}};
});
const window={from_ms:fixture.from_ms,to_ms:fixture.to_ms,points,issues:[],operation_issues:{},truncated:false};
const request={tag:"overview",window,filters,bucket_ms:3_600_000,include_trends:true};

function report(input:unknown){
  const answer=run(input);
  assert(answer.tag==="overview");
  return answer.value;
}

test("budget snapshot matches the Rust production contract",()=>{
 const {advisories:_,...production}=contract.production;
 assertEquals(budgets,production);
});

test("golden_parity_with_frontend_performance_report including retries and delivery fractions",()=>{
  const result=report(request);
  assertEquals(result.issues,[]);
  assertEquals(result.slo_rows.length,fixture.expected.length);
  for(const expected of fixture.expected){
    const {sample_count,delivery_ratio,p50_upper_ms,p95_upper_ms,...labels}=expected;
    const row=result.slo_rows.find(r=>Object.entries(r.labels).every(([k,v])=>Object.entries(labels).some(([name,value])=>k===name&&v===value)));
    assert(row!==undefined);
    assertEquals(row.labels,labels);
    assertEquals([row.sample_count,row.delivery_ratio,row.p50_upper_ms,row.p95_upper_ms],[sample_count,delivery_ratio,p50_upper_ms,p95_upper_ms]);
    assertEquals(row.coverage_status,"valid");
    assertEquals(row.trend?.reduce((s,p)=>s+p.count,0),row.sample_count);
    if(labels.milestone==="first_screen"||labels.milestone==="active") assertEquals(row.budget_status,"breach");
    if(labels.outcome==="timeout"||labels.engine==="webkit")assertEquals(row.budget_status,"observed");
  }
  assert(!JSON.stringify(result).includes("delivery_key"));
});

test("build_comparison_flags_the_24_december_builds_and_no_ordinary_one",()=>{
 for(const group of fixture.build_comparison){
  for(const expected of group.expected){
    const to_ms=Number(expected.day.slice(-2))*day;
    const rows=group.days.map(row=>({
      labels:{...group.labels,build:"cowboy-v"+row.build},at:Number(row.day.slice(-2))*day-1,
      buckets:row.bucket_counts.split(",").map(Number)
    }));
    const view=report({...request,window:{...window,from_ms:0,to_ms,points:rows},include_trends:false,bucket_ms:day});
    const {from_ms,...counts}=view.build_comparison;
    assertEquals(from_ms,to_ms-7*day);
    assertEquals(counts,expected.counts);
    const actual=view.build_regressions.map(r=>({build:r.labels.build.slice(8),over_ms:r.slower.map(s=>s.over_ms)}));
    assertEquals(actual.sort((a,b)=>Number(a.build)-Number(b.build)),expected.regressions);
    for(const row of view.build_regressions) for(const s of row.slower)assert(Number.isFinite(s.p_value)&&s.p_value<=0.0001);
  }
 }
});

test("analytical coverage and counts survive filters and candidate caps",()=>{
  const all=Array.from({length:10},(_,i)=>points.map(p=>({...p,labels:{...p.labels,build:"cowboy-v"+(i+1)},
    delivery:i===9 && p.labels.engine==="blink"?undefined:p.delivery}))).flat();
  const input={...request,include_trends:false,window:{...window,points:all.map(({delivery,...p})=>delivery===undefined?p:{...p,delivery})}};
  const first=report(input);
  const selected=report({...input,filters:{...filters,operation:["session.switch"],build:["cowboy-v1"],budget_status:["warn","breach"]}});
  assertEquals(first.coverage_status,"incomplete");
  assertEquals(first.matched_slo_rows,60);
  assertEquals(first.local_query_complete,true);
  assertEquals(first.status_counts,selected.status_counts);
  assertEquals(selected.coverage_status,first.coverage_status);
  assertEquals(selected.slo_rows[0]?.labels.build,"cowboy-v1");
});

test("conflicting retry suppresses percentiles",()=>{
 const row=points.find(p=>p.labels.milestone==="first_screen");
 assert(row!==undefined);
 const conflict={...row,buckets:row.buckets.map(n=>n+1)};
 const result=report({...request,window:{...window,points:[...points,conflict]}});
 assert(result.issues.some(i=>i==="inconsistent_delivery"));
 assert(result.slo_rows.filter(r=>r.labels.engine==="blink"&&r.labels.operation==="session.switch").every(r=>r.p95_upper_ms===null));
});

test("finite answers only, never fractional facts or replay state",async()=>{
  for(const n of [Infinity,-Infinity,NaN])assert(decodeRatio(n) instanceof Refusal);
  const locks={tag:"locks",metric:"sqlite.lock.hold.duration",stat:"sum",complete:true,
    groups:[{pool:"main",fingerprint:"a",count:2,sum_ns:125000000}]};
  const body={nowMs:0,facts:[locks]};
  assert(decodeCommand({...body,nowMs:0.5}) instanceof Refusal);
  const post=(value:unknown)=>worker.fetch(new Request("https://view.invalid/view",{method:"POST",body:JSON.stringify(value)}));
  const response=await post(body);
  assertEquals(response.status,200);
  assertEquals(await response.json(),{tag:"locks",value:[{metric:locks.metric,pool:"main",fingerprint:"a",sample_count:2,value:0.125,
    unit:"s",rank:1,coverage:"valid"}]});
  assertEquals((await post({...body,facts:[{...locks,groups:[{...locks.groups[0],sum_ns:1.5}]}]})).status,422);
  assertEquals((await post({...body,owner:"foreign"})).status,422);
});

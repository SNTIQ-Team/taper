// Run with the current web checkout's tsx loader and preload-rust.cjs.
// Arguments: a frozen pre-port GermanyGraph.tsx, compact graph JSON, receipt.
const fs=require('node:fs'), path=require('node:path'), vm=require('node:vm');
const assert=require('node:assert/strict');
const local=require('node:module').createRequire(path.join(process.cwd(),'package.json'));
const ts=local('typescript');
const {evaluate}=local('./core/rustEngine.ts');
const {buildOmnigram,WORKSPACE_ROOT,EU_DOMAIN,GERMANY_DOMAIN}=local('./modules/taper/omnitree.ts');
const [baseline,source,receipt]=process.argv.slice(2);
if(!receipt)throw Error('Expected frozen source file, compact graph and receipt');
const reference=fs.readFileSync(baseline,'utf8');
const raw=JSON.parse(fs.readFileSync(source));const input=raw.data??raw;
const graph=buildOmnigram(input.nodes,input.edges,input.kreise);
const start=reference.indexOf('      const lq = q.toLocaleLowerCase()');
const end=reference.indexOf('\n    }\n    return () => { clearTimeout(tid);',start);
const layStart=reference.indexOf('  const layoutChildren = ');
const layEnd=reference.indexOf('  const visibleIds = ',layStart);
const seedStart=reference.indexOf('const GEO:');
const seedEnd=reference.indexOf('interface ScreenRect',seedStart);
assert.ok(Math.min(start,end,layStart,layEnd,seedStart,seedEnd)>=0,'reference source changed');
function run(text){
  return vm.runInThisContext(ts.transpileModule(text,{compilerOptions:{target:ts.ScriptTarget.ES2022}}).outputText);
}
const search=run('(function(q,b){let found;const setAuthHits=v=>found=v;'+reference.slice(start,end)+';return found.map(n=>n.id)})');
const referenceLayout=run('(function(id,b,origin,parent,WORKSPACE_ROOT,EU_DOMAIN,GERMANY_DOMAIN){'+reference.slice(seedStart,seedEnd)+
'const built={current:b};const vn={current:new Map([[id,{tx:origin[0],ty:origin[1]}]])};'+
'if(parent)vn.current.set(b.upOf.get(id),{tx:parent[0],ty:parent[1]});const childIds=k=>b.childrenOf.get(k)??[];const targets=[];'+
'const ensureVNode=n=>{const item={id:n.id};targets.push(item);return item};'+reference.slice(layStart,layEnd)+
'layoutChildren(id);return targets.map(v=>[v.id,v.tx,v.ty])})');
const sorted=graph.nodes.filter(n=>!n.virtual).sort((a,b)=>a.name.localeCompare(b.name));
evaluate('taper.authority_index',sorted.map(n=>[n.id,n.kind,n.name]));
const queries=['cjeu','EuGH','ecj','ECB','EC','pflicht','Gerichtshof','ombudsman','омбудсмен','омБудСмен','захист','єс','München','Berlin','Sozial','Mahngericht','gerichte','Finanz','Ukraine','Landratsamt Erding','Datenschutz','Rechnung','парламент','юф','herrsching','Bundesagentur','Rück','ıx'];
for(const name of sorted.filter((_,index)=>index%407===0).map(n=>n.name)){
  queries.push(name,name.slice(0,6),name.slice(-5));
}
for(const query of queries){
  assert.deepEqual(evaluate('taper.authority_search',query),query.trim().length<2?[]:search(query.trim(),graph),query);
}
let max=0,count=0,targets=0;
for(const [id,kids] of graph.childrenOf){
  if(!kids.length)continue;
  const node=graph.byId.get(id);
  const parent=graph.byId.get(graph.upOf.get(id));
  const origin=[node.x,node.y],up=parent?[parent.x,parent.y]:null;
  const cat=k=>{const n=graph.byId.get(k);return n.virtual?'0v':n.kind};
  const children=id===WORKSPACE_ROOT || id===GERMANY_DOMAIN?kids:
      [...kids].sort((a,b)=>cat(a).localeCompare(cat(b))||graph.byId.get(a).name.localeCompare(graph.byId.get(b).name));
  const old=referenceLayout(id,graph,origin,up,WORKSPACE_ROOT,EU_DOMAIN,GERMANY_DOMAIN);
  const actual=evaluate('taper.branch_layout',{id,children,origin,parent:up});
  assert.equal(actual.length,old.length);
  for(let i=0;i<old.length;i++){
    assert.equal(actual[i][0],old[i][0]);
    max=Math.max(max,Math.abs(actual[i][1]-old[i][1]),Math.abs(actual[i][2]-old[i][2]));
  }
  count++;targets+=actual.length;
}
assert.ok(max<1e-7,String(max));
const report={authorities:sorted.length,queries:queries.length,branches:count,locations:targets,max_coordinate_error:max};
fs.writeFileSync(receipt,JSON.stringify(report,null,2)+'\n');console.log(report);

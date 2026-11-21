'use strict';
// Features from separate branches together: a blend tree drives the target of a 3-bone IK leg, a skinned strip
// follows the leg inside a matte-clipped group. Expected values come from the Rust core
// (crates/splinely_document/tests/cross_feature.rs).
const {test}=require('node:test');
const assert=require('node:assert/strict');
const path=require('node:path');
const fs=require('node:fs');
const {createRuntime,normalize}=require('../src/splinely.js');
const fixture=JSON.parse(fs.readFileSync(path.join(__dirname,'fixtures','cross-feature.json'),'utf8'));
const clone=v=>JSON.parse(JSON.stringify(v));

function element(id,tagName='path') {
  const attrs=new Map();
  return {id,tagName,attrs,style:undefined,getAttribute:k=>attrs.has(k)?attrs.get(k):null,setAttribute:(k,v)=>attrs.set(k,String(v)),removeAttribute:k=>attrs.delete(k),addEventListener(){},removeEventListener(){}};
}
function mount(project) {
  const svg=element('scene','svg');
  svg.children=project.nodes.map(n=>{const el=element(n.id);el.parentNode=svg;el.ownerSVGElement=svg;if(n.kind.d)el.setAttribute('d',n.kind.d);return el;});
  svg.ownerDocument={defaultView:{}};
  svg.querySelectorAll=selector=>selector==='[id]'?svg.children:[];
  svg.addEventListener=()=>{};svg.removeEventListener=()=>{};
  return {svg,runtime:createRuntime(svg,project,{autoTick:false})};
}
const numbers=d=>d.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi).map(Number);

test('blend tree → IK → skin inside a clipped group matches the Rust core',()=>{
  for(const expected of fixture.expected) {
    const project=clone(fixture.project);project.variables.reach=expected.reach;
    const {svg,runtime}=mount(project);
    const steps=Math.round(expected.time*600);for(let i=0;i<steps;i++)runtime.tick(expected.time/steps);
    const poses=new Map(runtime.bones().map(b=>[b.id,b]));
    for(const [id,x,y,rotation] of expected.bones) {
      const p=poses.get(id);
      for(const [a,b,what] of [[p.x,x,'x'],[p.y,y,'y'],[p.rotation,rotation,'rotation']])
        assert.ok(Math.abs(a-b)<1e-4,`t=${expected.time} reach=${expected.reach} ${id}.${what}: ${a} != ${b}`);
    }
    const strip=svg.children.find(e=>e.id==='strip');
    const got=numbers(strip.getAttribute('d')), want=numbers(expected.d);
    assert.equal(got.length,want.length);
    got.forEach((v,i)=>assert.ok(Math.abs(v-want[i])<=0.0011,`t=${expected.time} reach=${expected.reach} d[${i}] ${v} != ${want[i]}`));
    assert.deepEqual(runtime.diagnostics,[]);
    runtime.destroy();
  }
});

test('the combined rig is bounded by the same quotas as in Rust',()=>{
  const bad=mutate=>{const p=clone(fixture.project);mutate(p);return ()=>normalize(p);};
  assert.throws(bad(p=>{p.ikConstraints[0].limits=Array.from({length:33},()=>p.ikConstraints[0].limits[0]);}),/resource quota exceeded: ikChain/);
  assert.throws(bad(p=>{const b=p.nodes[0].skin.bones[0];p.nodes[0].skin.bones=Array.from({length:33},()=>b);}),/resource quota exceeded: skinBones/);
  assert.throws(bad(p=>{p.ikConstraints=Array.from({length:257},(_,i)=>({...p.ikConstraints[0],id:'leg'+i}));}),/resource quota exceeded: ikConstraints/);
});

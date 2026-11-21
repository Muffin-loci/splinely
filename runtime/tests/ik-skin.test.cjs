'use strict';
// IK chains and mesh skinning: the browser runtime must match the Rust core
// (fixture written by crates/splinely_document/tests/ik_chains.rs).
const {test}=require('node:test');
const assert=require('node:assert/strict');
const path=require('node:path');
const fs=require('node:fs');
const {createRuntime,normalize}=require('../src/splinely.js');
const fixture=JSON.parse(fs.readFileSync(path.join(__dirname,'fixtures','ik-skin.json'),'utf8'));

function element(id,tagName='path') {
  const attrs=new Map();
  return {id,tagName,attrs,style:undefined,getAttribute:k=>attrs.has(k)?attrs.get(k):null,setAttribute:(k,v)=>attrs.set(k,String(v)),removeAttribute:k=>attrs.delete(k),addEventListener(){},removeEventListener(){}};
}
function mount(project) {
  const svg=element('scene','svg');
  svg.children=project.nodes.map(n=>{const el=element(n.id);el.parentNode=svg;el.ownerSVGElement=svg;if(n.kind.d)el.setAttribute('d',n.kind.d);return el;});
  svg.ownerDocument={defaultView:{}};
  svg.querySelectorAll=selector=>selector==='[id]'?svg.children:[];
  return {svg,runtime:createRuntime(svg,JSON.parse(JSON.stringify(project)),{autoTick:false})};
}
const numbers=d=>d.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi).map(Number);

test('IK poses and skinned paths match the Rust core for every fixture case',()=>{
  const {svg,runtime}=mount(fixture.project);
  const strip=svg.children[0];
  for(const expected of fixture.expected) {
    const patch=new Map();
    for(const [id,property,value] of expected.set)patch.set(id,{...patch.get(id),[property]:value});
    for(const id of ['goal','hand','hint','hip'])runtime.set(id,patch.get(id) || null);
    const poses=new Map(runtime.bones().map(b=>[b.id,b]));
    for(const [id,x,y,rotation] of expected.bones) {
      const p=poses.get(id);
      for(const [a,b,what] of [[p.x,x,'x'],[p.y,y,'y'],[p.rotation,rotation,'rotation']])
        assert.ok(Math.abs(a-b)<1e-6,`${JSON.stringify(expected.set)} ${id}.${what}: ${a} != ${b}`);
    }
    const got=numbers(strip.getAttribute('d')), want=numbers(expected.d);
    assert.equal(got.length,want.length);
    got.forEach((v,i)=>assert.ok(Math.abs(v-want[i])<=0.0011,`d[${i}] ${v} != ${want[i]} (${strip.getAttribute('d')})`));
  }
  assert.deepEqual(runtime.diagnostics,[]);
});

test('invalid IK constraints and skins are rejected safely',()=>{
  const bad=mutate=>{const p=JSON.parse(JSON.stringify(fixture.project));mutate(p);return ()=>normalize(p);};
  assert.throws(bad(p=>{p.ikConstraints[0].chain=9;}),/more parents|chain/);
  assert.throws(bad(p=>{p.ikConstraints[0].target='knee';}),/moves with the chain/);
  assert.throws(bad(p=>{p.ikConstraints[0].mix=2;}),/mix/);
  assert.throws(bad(p=>{p.ikConstraints[0].limits[0].bone='goal';}),/not in the chain/);
  assert.throws(bad(p=>{p.nodes[0].skin.bones[0].weights.pop();}),/weights/);
  assert.throws(bad(p=>{p.nodes[0].kind.d='m0 0 l1 1';}),/absolute M L Q C Z/);
  assert.throws(bad(p=>{p.nodes[0].boneId='hip';}),/skinned node/);
  assert.throws(bad(p=>{p.ikConstraints[1].id='hip';}),/Duplicate|duplicate/);
  // Projects without the new fields behave exactly as before.
  const plain=JSON.parse(JSON.stringify(fixture.project));delete plain.ikConstraints;delete plain.nodes[0].skin;
  const {svg,runtime}=mount(plain);runtime.set('goal',{x:0,y:0});
  assert.equal(svg.children[0].getAttribute('d'),fixture.project.nodes[0].kind.d);
  assert.equal(runtime.bones().find(b=>b.id==='knee').rotation,60);
});

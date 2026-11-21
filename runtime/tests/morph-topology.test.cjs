'use strict';
// Topology-changing morph ("O" -> "B" -> "I", crates/splinely_document/tests/morph_topology.rs):
// the browser runtime interpolates the Rust-prepared keyframes to the same path data as Rust.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {createRuntime}=require('../src/splinely.js');
const fixture=require('./fixtures/morph-topology.json');
function element(id,tagName) {
  const attrs=new Map();
  return {id,tagName,attrs,getAttribute:k=>attrs.has(k)?attrs.get(k):null,setAttribute:(k,v)=>attrs.set(k,String(v)),removeAttribute:k=>attrs.delete(k),addEventListener(){},removeEventListener(){}};
}
const numbers=d=>(d.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi)||[]).map(Number);
const commands=d=>d.replace(/[^A-Za-z]/g,'');

test('O -> B -> I morph keyframes interpolate like the Rust core',()=>{
  const svg=element('scene','svg');
  const shapes=fixture.project.nodes.map(n=>{const e=element(n.id,'path');e.ownerSVGElement=svg;e.parentNode=svg;return e;});
  svg.ownerDocument={defaultView:{}};
  svg.querySelectorAll=selector=>selector==='[id]'?shapes:[];
  const f=createRuntime(svg,fixture.project,{autoTick:false});
  let now=0;
  for(const {time,d} of fixture.expected) {
    f.tick(time-now);now=time;
    const got=shapes[0].getAttribute('d');
    assert.equal(commands(got),commands(d),`structure at ${time}`);
    const a=numbers(got),b=numbers(d);
    assert.equal(a.length,b.length);
    a.forEach((v,i)=>assert.ok(Math.abs(v-b[i])<1e-6,`t=${time} #${i}: ${v} != ${b[i]}`));
  }
  assert.equal(f.diagnostics.length,0,String(f.diagnostics));
  f.destroy();
});

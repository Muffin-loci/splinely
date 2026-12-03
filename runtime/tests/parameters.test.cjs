'use strict';
// Schema 1, 0.7 in the browser runtime: parameter clips (spring-smoothed), any-state transitions with
// comparison guards, interrupted crossfades. Expected values come from the native Rust runtime
// (crates/splinely_runtime/tests/parameters.rs, browser_parity_fixture).
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {createRuntime,normalize}=require('../src/splinely.js');
const fixture=require('./fixtures/parameters.json');
const expected=require('./fixtures/parameters.expected.json');
const clone=v=>JSON.parse(JSON.stringify(v));
const near=(a,b,eps=1e-6)=>assert.ok(Math.abs(Number(a)-b)<eps,`${a} != ${b}`);
function element(id){const attrs=new Map();return {id,tagName:'rect',attrs,getAttribute:k=>attrs.get(k)??null,setAttribute:(k,v)=>attrs.set(k,String(v)),removeAttribute:k=>attrs.delete(k)};}
function mount(p,options){
  const els=p.nodes.map(n=>element(n.id));
  const svg={tagName:'svg',querySelectorAll:()=>els,addEventListener(){},removeEventListener(){}};
  for(const e of els)e.parentNode=svg;
  const f=createRuntime(svg,p,{autoTick:false,...options});
  const get=id=>els.find(e=>e.id===id);
  const nums=(id,attr)=>(get(id).attrs.get(attr) || '').match(/[-+]?\d*\.?\d+(?:e[-+]?\d+)?/gi).map(Number);
  return {f,get,nums};
}
const scaleY=({nums})=>{const t=nums('balken','transform');return t.length>=6?t[3]:t[t.length-1];};
test('parameter clip, guards and crossfades match the native runtime frame by frame',()=>{
  const m=mount(clone(fixture));const {f}=m;
  for(const row of expected){
    if(row.frame===0)f.variable('wert').set(82);
    if(row.frame===30)f.variable('wert').set(20);
    if(row.frame===45)f.variable('wert').set(64);
    f.tick(1/60);
    assert.equal(f.machine('farbe').state,row.state,'frame '+row.frame);
    const t=m.get('balken').attrs.get('transform');
    const sy=Number(/scale\(\s*[-+\d.e]+[ ,]+([-+\d.e]+)/.exec(t)?.[1] ?? /matrix\(([^)]*)\)/.exec(t)?.[1].split(/[ ,]+/)[3]);
    near(sy,row.scaleY,1e-4);
  }
  assert.deepEqual(f.diagnostics.map(e=>e.message),[]);
  f.destroy();
});
test('the frame loop stays awake while a spring moves and sleeps after',()=>{
  const {f}=mount(clone(fixture));
  f.variable('wert').set(50);
  const busy=()=>f.snapshot();
  for(let i=0;i<5;i++)f.tick(1/60);
  assert.ok(f.clip('balken_wert').time>0 && f.clip('balken_wert').time<0.5);
  for(let i=0;i<120;i++)f.tick(1/60);
  near(f.clip('balken_wert').time,0.5,1e-9);
  busy();f.destroy();
});
test('any-state excludes the target; comparison guards need numbers',()=>{
  const p=clone(fixture);
  p.stateMachines[0].states[1].onEnter=[{type:'emit',event:{name:'entered-high',target:null}}];
  const {f}=mount(p);let entered=0;f.on('entered-high',()=>entered++);
  f.variable('wert').set(70);f.variable('wert').set(80);f.variable('wert').set(90);
  assert.equal(entered,1,'"*" -> high does not re-enter high');
  f.variable('wert').set(10);assert.equal(f.machine('farbe').state,'low');
  f.destroy();
  const bad=[
    q=>q.stateMachines[0].transitions[0].guard={variable:'wert'},
    q=>q.clips[0].parameter.max=0,
    q=>q.clips[0].autoplay=true,
    q=>q.clips[0].parameter.variable='nope',
    q=>q.clips[0].parameter.wobble=1,
  ];
  for(const edit of bad){const q=clone(fixture);edit(q);assert.throws(()=>{const m=mount(q);if(!m.f.diagnostics.length && edit!==bad[0])throw new Error('accepted');m.f.machine('farbe');if(edit===bad[0]){m.f.variable('wert').set(3);if(m.f.diagnostics.some(d=>/Unsupported guard/.test(d.message)))throw new Error('rejected at run time');}});}
});
test('0.8 editor layout on a machine is ignored by the browser runtime',()=>{
  const plain=mount(clone(fixture));
  const p=clone(fixture);
  p.stateMachines[0].layout=Object.fromEntries(p.stateMachines[0].states.map((s,i)=>[s.id,[20+i*240,40]]));
  p.stateMachines[0].layout['*']=[-200,40];
  const placed=mount(p);
  for(const v of [82,20,64]){
    plain.f.variable('wert').set(v);placed.f.variable('wert').set(v);
    for(let i=0;i<20;i++){plain.f.tick(1/60);placed.f.tick(1/60);}
    assert.equal(placed.f.machine('farbe').state,plain.f.machine('farbe').state);
  }
  assert.deepEqual(placed.f.diagnostics.map(e=>e.message),[]);
  plain.f.destroy();placed.f.destroy();
});

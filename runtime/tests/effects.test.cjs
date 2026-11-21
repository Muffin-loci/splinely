'use strict';
// Clip/mask members and image nodes are ordinary runtime nodes: the exporter writes members inside
// <clipPath>/<mask> with their own ids, so the runtime animates the matte like any shape.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {createRuntime}=require('../src/splinely.js');
const number=value=>({type:'number',value});
function element(id,tagName) {
  const attrs=new Map();
  return {id,tagName,attrs,getAttribute:k=>attrs.has(k)?attrs.get(k):null,setAttribute:(k,v)=>attrs.set(k,String(v)),removeAttribute:k=>attrs.delete(k),addEventListener(){},removeEventListener(){}};
}
const project={schemaVersion:1,width:100,height:100,
  imageAssets:[{id:'pic-data',mimeType:'image/png',width:1,height:1,dataBase64:'iVBORw0KGgo='}],
  mattes:[{id:'hole',kind:'clip',nodes:['window']},{id:'fade',kind:'luminance',nodes:['ramp'],region:[0,0,100,100]}],
  nodes:[
    {id:'window',kind:{type:'circle',cx:0,cy:0,radius:20},transform:{x:50,y:50}},
    {id:'ramp',kind:{type:'rect',x:0,y:0,width:100,height:100},style:{opacity:1}},
    {id:'pic',kind:{type:'image',x:0,y:0,width:40,height:30,assetId:'pic-data'},effects:{clip:'hole',mask:'fade',filter:[{type:'gaussianBlur',stdDevX:2,stdDevY:2}]}},
  ],
  clips:[{id:'peek',duration:2,looping:false,autoplay:true,tracks:[
    {nodeId:'window',property:'x',keyframes:[{time:0,value:number(50),easing:{type:'linear'}},{time:2,value:number(90)}]},
    {nodeId:'pic',property:'width',keyframes:[{time:0,value:number(40),easing:{type:'linear'}},{time:2,value:number(80)}]}]}]};

test('clip members and image nodes animate through their exported elements',()=>{
  const svg=element('scene','svg'),clip=element('hole','clipPath'),win=element('window','circle'),ramp=element('ramp','rect'),pic=element('pic','image');
  for(const e of [clip,win,ramp,pic]){e.ownerSVGElement=svg;e.parentNode=svg;}
  svg.ownerDocument={defaultView:{}};
  svg.querySelectorAll=selector=>selector==='[id]'?[clip,win,ramp,pic]:[];
  const f=createRuntime(svg,project,{autoTick:false});
  f.tick(1);
  assert.match(win.getAttribute('transform'),/^translate\(70 0\)|^translate\(70 /);
  assert.equal(Number(pic.getAttribute('width')),60);
  assert.equal(f.diagnostics.length,0,String(f.diagnostics));
  f.destroy();
});

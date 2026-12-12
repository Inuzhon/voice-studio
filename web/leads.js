'use strict';
const $=id=>document.getElementById(id);
const token=document.querySelector('meta[name=session]').content;
const fmt=n=>n.toFixed(1).replace('.',',');
const names={v4:'Eleven v4',v3:'Eleven v3',multi:'Multilingual v2',flash:'Flash v2.5',qwen:'Qwen 0.6B',scene:'Eleven v4 · сюжет'};
const title=r=>r.series==='stock'?'Библиотека · '+(r.name==='Люсия'?'Laura':'Callum')+' · v3':names[r.series];
const el=(tag,text,cls)=>{const node=document.createElement(tag);node.textContent=text;if(cls)node.className=cls;return node};
const button=(text,handler)=>{const b=el('button',text);b.onclick=handler;return b};
const status=s=>$('status').textContent=s;
let data,selected,playerURL,epoch=0;
async function request(op,args={},audio=false){
  const res=await fetch('/api',{method:'POST',headers:{'X-Session':token,'Content-Type':'application/json'},body:JSON.stringify({op,...args})});
  if(!res.ok)throw Error((await res.json()).error);
  return audio?res.blob():res.json();
}
function reset(){
  epoch++;
  $('audio').pause();$('audio').removeAttribute('src');
  if(playerURL)URL.revokeObjectURL(playerURL);
  playerURL=null;
  $('player').hidden=true;
  document.querySelectorAll('.playing').forEach(b=>b.classList.remove('playing'));
}
async function play(track,i,btn){
  reset();
  const version=epoch;
  btn.classList.add('playing');
  const role=selected.name, item=selected.takes[i];
  $('player').hidden=false;
  $('now').textContent='Загружаем запись…';
  try{
    const audio=track?await request('leadAudio',{series:track.series,key:track.key,idx:i},true):await request('audio',{id:item.id,take:''},true);
    if(version!==epoch)return;
    $('now').textContent=role+'  /  '+(i+1)+'  /  '+(track?title(track):'Оригинал');
    playerURL=URL.createObjectURL(audio);
    $('audio').src=playerURL;
    await $('audio').play();
  }catch(e){if(version===epoch)$('now').textContent=e.message}
}
function listenButton(label,track,i){
  const b=button(label,()=>play(track,i,b));
  return b;
}
function draw(chosen){
  reset();selected=chosen;status('');
  const scene=chosen.series==='scene';
  const all=data.filter(r=>r.key===chosen.key);
  const rows=all.filter(r=>(r.series==='scene')===scene).sort((a,b)=>b.profile-a.profile);
  const selector=$('roles');selector.replaceChildren();
  for(const key of new Set(data.map(r=>r.key))){
    const available=data.filter(r=>r.key===key&&(r.series==='scene')===scene);
    const entry=available.find(r=>r.series===chosen.series)||available[0];
    if(!entry)continue;
    const b=button(entry.name,()=>draw(entry));b.setAttribute('aria-pressed',String(key===chosen.key));selector.append(b);
  }
  if(all.some(r=>r.series==='scene')){
    const next=all.find(r=>r.series===(scene?'v4':'scene'));
    if(next)selector.append(button(scene?'К сравнению моделей':'Пролог и погоня',()=>draw(next)));
  }
  $('context').textContent=chosen.name+'  ·  24 записи в профиле  ·  '+fmt(chosen.active_ms/1000)+' с активного звука  ·  '+chosen.takes.length+' контрольных реплик  ·  Оригиналы к профилю '+fmt(chosen.baseline)+'  ·  Стабильность оригиналов '+fmt(chosen.original_stability);
  if(scene)status('Проверка на сюжетных репликах. Метки сцен могут относиться к собеседнику. Сверяй оригинал на слух.');
  const table=$('ranking');table.replaceChildren();
  for(const r of rows){
    const tr=el('tr','',r===chosen?'current':'');
    const td=el('td',''),b=button(title(r),()=>draw(r));
    b.setAttribute('aria-pressed',String(r===chosen));td.append(b);tr.append(td);
    for(const k of ['profile','pair','stability']){
      const best=Math.max(...rows.map(x=>x[k]));
      tr.append(el('td',fmt(r[k]),best===r[k]?'top':''));
    }
    const ratio=r.takes.map(t=>t.ms/t.original_ms).sort((a,b)=>a-b);
    tr.append(el('td',fmt(r.wer)+'%'),el('td',((ratio[2]+ratio[3])/2).toFixed(2).replace('.',',')+'×'));
    table.append(tr);
  }
  $('label').textContent=chosen.name+'  /  '+title(chosen);
  $('tip').textContent='Точное совпадение слов по GigaAM · '+chosen.exact+' из '+chosen.takes.length+(chosen.voice?'  ·  '+chosen.cost+(chosen.metered?' по character-cost':' по расчёту'):'  ·  локально на CPU');
  $('pin').hidden=!chosen.voice;
  $('pin').onclick=()=>{
    const k='vs-cloud:'+chosen.key,previous=localStorage.getItem(k);
    const value=JSON.stringify({provider:'ElevenLabs',model:chosen.model,voice:chosen.voice,format:'mp3'});
    if(previous&&previous!==value&&!confirm('Заменить привязку голоса для профиля «'+chosen.name+' · Диалоги» в этом браузере?'))return;
    localStorage.setItem(k,value);
    status('Сохранено в этом браузере. В студии выбери «'+chosen.name+' · Диалоги» и нажми «Голос профиля».');
  };
  const lines=$('lines');lines.replaceChildren();
  chosen.takes.forEach((take,i)=>{
    const card=el('article','');
    card.append(el('small',String(i+1).padStart(2,'0')+'   /   '+take.label),el('strong',take.text),
      el('small','GigaAM  ·  '+take.asr,take.errors?'':'top'),
      el('div','К профилю '+fmt(take.profile)+'   ·   К реплике '+fmt(take.original)+'   ·   '+fmt(take.original_ms/1000)+' → '+fmt(take.ms/1000)+' с'));
    if(scene)card.append(el('small','Исходная реплика к профилю · '+fmt(take.baseline)));
    const controls=el('div','','row');
    controls.append(listenButton('▶ Оригинал',null,i),listenButton('▶ '+title(chosen),chosen,i));
    const alt=rows.find(r=>r.series===(chosen.series==='v4'?'multi':'v4'));
    if(alt)controls.append(listenButton('▶ '+title(alt),alt,i));
    card.append(controls);lines.append(card);
  });
}
window.addEventListener('pagehide',reset);
request('leadReport').then(results=>{
  data=results;
  draw(data.find(r=>r.series==='v4')||data[0]);
}).catch(e=>status(e.message));

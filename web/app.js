'use strict';
const $=id=>document.getElementById(id);
const paths={
cut:'M8 8l13 12M8 16L21 4M9 6.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M9 17.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0',
person:'M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 20a8 6 0 0 1 16 0',
play:'M7 4l13 8-13 8z',pause:'M8 5v14M16 5v14',back:'M5 5v14M19 5L8 12l11 7z',
loop:'M4 10V8a3 3 0 0 1 3-3h13l-3-3M20 5l-3 3M20 14v2a3 3 0 0 1-3 3H4l3 3M4 19l3-3',
download:'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',upload:'M12 16V4M7 9l5-5 5 5M4 16v4h16v-4',
wave:'M2 10v4m4-8v12m4-16v20m4-15v10m4-13v16m4-10v4',left:'M15 5l-7 7 7 7',right:'M9 5l7 7-7 7',
search:'M18 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0Zm-2 6 6 6',queue:'M9 6h12M9 12h12M9 18h12M3 6h1M3 12h1M3 18h1',
star:'M12 2l3.1 6.4 7 1-5.1 5 1.2 7-6.2-3.3-6.2 3.3 1.2-7-5.1-5 7-1z',
box:'M12 2l9 5v10l-9 5-9-5V7zM3 7l9 5 9-5m-9 5v10M8 4l9 5',
layers:'M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5',
sliders:'M3 6h5m5 0h8M3 17h11m5 0h2M13 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0ZM19 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0Z',
info:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 11v6M12 7v.5',gear:'M12 2l2 2 3-.3 1.2 2.9L21 8l-.4 3 1.4 2.4-2.2 2-.4 3-3 .5-2 2.2-2.5-1.3L9 21l-2-2.2-2.8-.5-.3-3L2 13l1.5-2.3L3 8l2.8-1.4L7 3.7l3 .3zM16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0Z',
undo:'M8 4L3 9l5 5M3 9h11a6 6 0 0 1 0 12h-3',close:'M5 5l14 14M19 5 5 19',check:'M4 12l5 5L20 6'
};
const svg=name=>'<svg aria-hidden="true" fill="'+(['play','back'].includes(name)?'currentColor':'none')+'" viewBox="0 0 24 24" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><path d="'+paths[name]+'"/></svg>';
document.querySelectorAll('[data-icon]').forEach(x=>x.insertAdjacentHTML('afterbegin',svg(x.dataset.icon)));
const localKey=document.querySelector('[name=session]').content;
let token=localKey||sessionStorage.getItem('voice-invite')||'';
const esc=v=>String(v??'').replace(/[<>&"']/g,x=>({'<':'&lt;','>':'&gt;','&':'&amp;','"':'&quot;',"'":'&#39;'}[x]));
const num=n=>Number(n).toLocaleString('ru-RU'), sec=s=>(s/48000).toFixed(2).replace('.',',')+' с';
const clean=s=>s.replace(/~[^~]*~/g,' ').replace(/\s+/g,' ').trim();
const time=t=>new Date(t*1000).toLocaleTimeString('ru-RU',{hour:'2-digit',minute:'2-digit'});
const clock=s=>[Math.floor(s/60),Math.floor(s%60)].map(n=>String(n).padStart(2,'0')).join(':')+'.'+String(Math.floor(1000*s)%1000).padStart(3,'0');
let info,row,entry,take,offset=0,total=0,rows=[],view=0,request=0,dirty=false,saving=Promise.resolve(),timer,noticeTimer,queryTimer,jobs=[],modalMode='',busy=false;
function notice(message,error=false){
  clearTimeout(noticeTimer);
  const el=$('notice');
  if($('modal').open)$('modal').append(el);else document.body.append(el);
  el.hidden=false;el.classList.toggle('error',error);el.textContent=message;
  noticeTimer=setTimeout(()=>el.hidden=true,error?8500:3300);
}
async function api(op,args={},file){
  const payload=JSON.stringify({op,...args});
  const r=await fetch(file?'/upload':'/api',{method:'POST',headers:{'X-Session':token,'Content-Type':file?'application/octet-stream':'application/json'},body:file?new Blob([payload+'\n',file]):payload});
  if(!r.ok){
    const msg=(await r.json()).error;
    if(!localKey&&/приглашени/i.test(msg))window.requestLogin?.(msg);
    throw Error(msg);
  }
  if(op==='audio'||op==='pilotAudio'||op==='compareAudio'||op==='elevenPreview'||op==='sceneAudio')return r.blob();
  if(op==='preview')return r.arrayBuffer();
  return r.json();
}
window.addEventListener('unhandledrejection',e=>notice(e.reason?.message||String(e.reason),true));
window.addEventListener('beforeunload',e=>{if(dirty){e.preventDefault();e.returnValue=''}});
window.addEventListener('pagehide',()=>{
  if(dirty&&row)fetch('/api',{method:'POST',keepalive:true,headers:{'X-Session':token,'Content-Type':'application/json'},body:JSON.stringify({op:'save',id:row.id,draft:draft(),base:entry.revision})}).catch(()=>{});
});
let styles={},styleKey=()=>$('engine').value==='VoxCPM2'?'style':'zonos_style';
function draft(){
  return {text:$('text').value,actor:$('actor').value,notes:$('notes').value,...styles,star:$('star').classList.contains('active')};
}
let edit=0;
function changed(){
  if($('engine').value!=='Qwen3-TTS')styles[styleKey()]=$('style').value;
  dirty=true;edit++;$('saved').textContent='Есть правки';$('chars').textContent=$('text').value.length+' зн.';
  clearTimeout(timer);timer=setTimeout(()=>save().catch(e=>notice(e.message,true)),450);
}
async function save(){
  clearTimeout(timer);
  if(!dirty||!row)return saving;
  const id=row.id,d=draft(),ver=edit;
  saving=saving.catch(()=>{}).then(async()=>{
    if(row.id!==id||!dirty)return;
    const result=await api('save',{id,draft:d,base:entry.revision});
    if(row.id===id){
      if(result.conflict){
        entry.conflict=true;
        if(ver===edit){
          dirty=false;
          $('saved').textContent='Сохранено как предложение';
          $('reloadLine').hidden=false;
          notice('Текст изменился у коллеги. Твой вариант в обсуждении. Обнови реплику для продолжения.',true);
        }
        return;
      }
      entry.conflict=false;
      entry.revision=result.revision;
      if(result.last)window.showLastChange?.(result.last);
    }
    if(row.id===id && ver===edit){
      entry.draft=d;dirty=false;$('saved').textContent='Сохранено';
      const item=rows.find(x=>x.row.id===id);
      if(item){item.draft=d;renderList()}
    }
  });
  return saving;
}
for(const id of ['text','style','actor','notes'])$(id).oninput=changed;
$('star').onclick=()=>{$('star').classList.toggle('active');changed()};
$('restore').onclick=()=>{$('text').value=row.ru.replace(/~[^~]*~/g,' ').replace(/\s+/g,' ').trim();changed()};
function storyPlace(s){
  return s?(s.inferred?'≈ ':'')+'Гл. '+s.chapter+' · '+(s.group==='INT_PROLO'?'Пролог':s.group)+' · '+s.scene:'Без привязки к главе';
}
function storyFilters(){
  return {order:$('storyOrder').value,chapter:$('chapter').value,group:$('mission').value,direct:$('direct').checked};
}
function missions(preferred=''){
  const c=$('chapter').value,select=$('mission');
  $('direct').disabled=c==='unknown';
  if(c==='unknown')$('direct').checked=false;
  const options=info.story.groups.filter(m=>(!c||c==='mapped'||String(m.chapter)===c)&&(!$('direct').checked||!m.inferred));
  select.replaceChildren(new Option('Все миссии',''),...options.map(m=>new Option((m.inferred?'≈ ':'')+m.number+' · '+(m.group==='INT_PROLO'?'Пролог':m.group)+' · '+num(m.single),m.group)));
  select.disabled=!options.length;
  if(options.some(m=>m.group===preferred))select.value=preferred;
}
function renderList(){
  const list=$('rows'),scroll=list.scrollTop;
  list.innerHTML=rows.map(({row:r,draft:d,ready,takes})=>'<button class="row '+(r.id===row?.id?'sel':'')+'" data-id="'+r.id+'"><div class="lineMeta"><span title="'+esc(r.label)+'">'+esc(d?.actor||r.wave)+'</span>'+(d?.star?'<b class="fav">★</b>':'')+(ready?'<b class="good">✓</b>':takes?'<b class="warn">●</b>':'')+'<span>'+(r.samples?sec(r.samples):'—')+'</span></div><div class="rowText">'+esc(d?.text||clean(r.ru)||clean(r.en)||r.label)+'</div></button>').join('')||'<div class="empty">Нет подходящих реплик</div>';
  rows.forEach((v,i)=>{if(v.best!=null)list.children[i].querySelector('.lineMeta').lastElementChild.insertAdjacentHTML('beforebegin','<b class="good" title="Лучшее сходство тембра">'+num(v.best)+'%</b>')});
  rows.forEach(({row:r},i)=>{
    if(rows[i].published)list.children[i].querySelector('.lineMeta').lastElementChild.insertAdjacentHTML('beforebegin','<b class="good">В игре</b>');
    const tag=document.createElement('span');
    tag.className='storyMark'+(!r.story||r.story.inferred?' guess':'');
    tag.textContent=(offset+i+1)+' · '+storyPlace(r.story);
    tag.title=tag.textContent;
    list.children[i].prepend(tag);
  });
  const mode=$('storyOrder').value;
  $('storyHint').textContent=mode==='heard'?'Первые распознавания в игре. Учитываются только отслеживаемые реплики.':mode==='story'?'Порядок сцен примерный. ≈ Глава определена по сокращению.':'Исходный порядок каталога. ≈ Предполагаемая глава.';
  if(!rows.length&&mode==='heard')list.firstElementChild.textContent='Пока нет совпадений. Запусти Play-Voice.cmd с открытой студией и проверь фильтры.';
  list.scrollTop=scroll;
  $('count').textContent=num(total);$('page').textContent=total?num(offset+1)+'–'+num(offset+rows.length)+' из '+num(total):'0';
  $('prev').disabled=!offset;$('next').disabled=offset+rows.length>=total;
}
async function search(reset=true,focusRow='',anchor=''){
  if(reset)offset=0;
  const key=++request;
  const result=await api('list',{...storyFilters(),query:$('query').value,bank:$('bank').value,filter:$('filter').value,offset,anchor});
  if(key!==request)return;
  rows=result.rows;total=result.count;offset=result.offset;renderList();$('rows').scrollTop=0;
  localStorage.setItem('voiceStory',JSON.stringify(storyFilters()));
  if(focusRow&&rows.length){
    const next=rows.find(x=>x.row.id===anchor)||(focusRow==='last'?rows.at(-1):rows[0]);
    if(next.row.id!==row?.id)await select(next.row.id);
    $('rows').querySelector('.sel')?.scrollIntoView({block:'nearest'});
  }
}
$('beginStory').onclick=()=>{
  clearTimeout(queryTimer);
  $('storyOrder').value='story';$('chapter').value='1';$('direct').checked=false;missions();
  $('filter').value='single';$('query').value='';$('bank').value='';
  return search(true,'first');
};
$('chapter').onchange=()=>{missions();return search(true,'first')};
$('direct').onchange=()=>{missions($('mission').value);return search(true,'first')};
$('mission').onchange=()=>search(true,'first');
$('storyOrder').onchange=()=>{
  if($('storyOrder').value==='heard'){
    $('chapter').value='';$('direct').checked=false;missions();$('query').value='';$('bank').value='';$('filter').value='single';
  }
  return search(true,'first');
};
$('rows').onclick=e=>{const el=e.target.closest('[data-id]');if(el)select(el.dataset.id)};
$('query').oninput=()=>{clearTimeout(queryTimer);queryTimer=setTimeout(()=>search(),190)};
$('bank').onchange=$('filter').onchange=()=>search();
$('prev').onclick=()=>{offset=Math.max(0,offset-70);return search(false,'first')};
$('next').onclick=()=>{offset+=70;return search(false,'first')};
$('context').onclick=()=>{$('chapter').value='';$('direct').checked=false;missions();$('storyOrder').value='catalog';$('query').value=row.selector;$('filter').value='single';$('bank').value='';search()};
async function select(id){
  const key=++view;
  let data;
  do{
    await save();
    if(key!==view)return;
    const snapshot=edit;
    data=await api('line',{id});
    if(key!==view)return;
    if(edit===snapshot&&!dirty)break;
  }while(true);
  stop();clearTrack('A');clearTrack('B');cursor=0;focus='A';row=data.row;entry=data.entry;entry.ranks=data.ranks;
  entry.trash=data.trash;
  entry.published=data.published;
  entry.revision=data.revision;
  window.showLastChange?.(entry.history?.at(-1));
  $('reloadLine').hidden=true;
  localStorage.setItem('line',row.id);
  $('lineTitle').textContent=row.label||row.wave;
  $('scene').textContent=storyPlace(row.story)+'   /   '+row.stream;
  $('scene').title=(row.bank||'Без банка')+' · '+storyPlace(row.story);
  $('english').textContent=row.en||'Нет английского текста';
  $('star').classList.toggle('active',entry.draft.star);
  styles={style:entry.draft.style||'',zonos_style:entry.draft.zonos_style||''};
  $('style').value=styles[styleKey()];
  for(const name of ['actor','text','notes'])$(name).value=entry.draft[name];
  $('saved').textContent='';$('chars').textContent=$('text').value.length+' зн.';
  if($('reference').value==='original')$('reference').value='';
  $('duration').textContent=' / '+clock(row.samples/48000);
  $('context').disabled=!row.selector;
  $('ruler').innerHTML=Array.from({length:6},(_,i)=>'<span>'+(row.samples/48000*i/5).toFixed(2)+'</span>').join('');
  $('origDb').textContent='';$('hintA').textContent=row.status==='single'?'Извлечение WAV…':'Нет однозначной связи со звуком';
  $('sync').textContent='';$('import').disabled=row.status!=='single';
  renderList();modelStatus();paint();
  chooseTake(entry.selected||entry.takes.find(t=>t.id===entry.published)?.id||entry.takes.at(-1)?.id);
  if(row.status==='single')await loadAudio('A','');
}
function modelStatus(){
  if(!info)return;
  if(Cloud.update(info,row))return;
  const engine=$('engine').value,msg=info.models[engine]||'Модель недоступна',ready=msg.startsWith('OK');
  const qwen=engine==='Qwen3-TTS';
  $('style').parentElement.hidden=qwen;
  $('chips').hidden=qwen;
  $('reference').options[0].textContent=qwen?'Авто · оригинал реплики':'Без образца';
  $('generate').disabled=!ready||row?.status!=='single';
  $('status').textContent=ready?'Готова':'Недоступна';
  $('status').classList.toggle('warn',!ready);
  $('warning').textContent=ready?(qwen?'0.6B · CPU · Тембр задаёт образец. Для серии выбери профиль роли.':''):msg;
  $('style').placeholder=engine==='VoxCPM2'?'Опиши голос и интонацию…':'Эмоция или delivery.tempo=1';
}
$('engine').onchange=()=>{$('style').value=styles[styleKey()]||'';modelStatus()};
$('chips').innerHTML=['Спокойно','Шёпот','Злость','Радость','Грусть','Страх'].map(s=>'<button>'+s+'</button>').join('');
$('chips').onclick=e=>{if(e.target.tagName==='BUTTON'){$('style').value=e.target.textContent;changed()}};
async function refreshInfo(){
  const heard=info?.story?.heard;
  info=await api('info');
  $('modelLibrary').hidden=info.missingModels===undefined;
  $('modelLibrary').textContent=info.missingModels?'Установить модели · доступно '+info.missingModels:'Локальные модели · проверить';
  if(heard!=null&&info.story.heard!==heard&&$('storyOrder').value==='heard')await search(false);
  $('panelBtn').hidden=!info.comparison;
  window.teamControls?.();
  const accepted=Object.values(info.packages).reduce((a,b)=>a+b,0);
  $('approved').textContent='· в пакете '+num(accepted);$('indexInfo').textContent=num(info.unique)+' реплик со звуком   /   '+num(info.takes)+' дубл.';
  const pub=info.published;
  $('inGame').textContent='В игре · '+num(pub.lines);
  $('cutscenes').textContent='Сцены · '+num(pub.scenes);
  $('cutscenes').disabled=!pub.scenes;
  $('libraryWarning').hidden=!pub.errors;
  $('libraryWarning').textContent='Не удалось загрузить дублей из игры: '+num(pub.errors);
  $('space').textContent='Свободно '+(info.free/1073741824).toFixed(1)+' ГиБ';
  modelStatus();
}

const tracks={A:null,B:null};
const player=new Audio();
let context,focus='A',cursor=0,loop=false;
function clearTrack(k){
  if(tracks[k])URL.revokeObjectURL(tracks[k].url);
  tracks[k]=null;draw(k);
}
async function loadAudio(k,takeId){
  const id=row.id;
  try{
    const blob=await api('audio',{id,take:takeId});
    context??=new AudioContext({sampleRate:48000});
    const buffer=await context.decodeAudioData(await blob.arrayBuffer());
    if(id!==row.id || (k==='B'&&take?.id!==takeId))return;
    if(tracks[k])URL.revokeObjectURL(tracks[k].url);
    const data=buffer.getChannelData(0);
    tracks[k]={data,url:URL.createObjectURL(blob)};
    let peak=0,power=0;
    for(const a of data){peak=Math.max(peak,Math.abs(a));power+=a*a}
    const db=x=>(20*Math.log10(x||1e-6)).toFixed(1);
    $(k==='A'?'origDb':'takeDb').textContent=db(Math.sqrt(power/data.length))+' дБ RMS · пик '+db(peak);
    $('hint'+k).textContent='';draw(k);paint();
  }catch(e){
    if(id===row.id && (k==='A'||take?.id===takeId)){$('hint'+k).textContent='Ошибка чтения';notice(e.message,true)}
  }
}
function draw(k){
  const c=$('wave'+k),w=c.clientWidth,h=c.clientHeight,scale=window.devicePixelRatio||1;
  c.width=w*scale;c.height=h*scale;
  const ctx=c.getContext('2d');ctx.scale(scale,scale);
  const a=tracks[k]?.data;
  ctx.fillStyle='#41434b';ctx.fillRect(0,h/2,w,1);
  if(!a)return;
  ctx.fillStyle=k==='A'?'#6fd8c1':'#ffbf56';
  for(let i=0;i<w;i+=2){
    let hi=0,lo=0;
    for(let j=Math.floor(i*a.length/w);j<Math.min(a.length,Math.floor((i+2)*a.length/w));j++){hi=Math.max(hi,a[j]);lo=Math.min(lo,a[j])}
    ctx.fillRect(i,h/2-hi*h*.55,1.55,Math.max(1,(hi-lo)*h*.55));
  }
}
function paint(){
  const d=row?.samples/48000||1;
  $('needle').style.left='calc(16px + (100% - 32px) * '+ Math.min(1,cursor/d)+')';
  $('position').textContent=clock(cursor);
  $('play').disabled=!tracks[focus];
  for(const k of ['A','B']){
    $('play'+k).disabled=$('download'+k).disabled=!tracks[k];
    $(k==='A'?'orig':'dub').classList.toggle('focus',focus===k);
  }
}
function tick(){
  if(!player.paused){cursor=player.currentTime;paint();requestAnimationFrame(tick)}
}
function stop(){player.pause();$('play').innerHTML=svg('play')}
async function play(k,force=false){
  if(!tracks[k])return;
  if(!force && focus===k&&!player.paused){stop();return}
  stop();focus=k;
  if(player.src!==tracks[k].url)player.src=tracks[k].url;
  if(cursor>=row.samples/48000-.015)cursor=0;
  player.currentTime=cursor;player.playbackRate=Number($('speed').value);
  try{await player.play();$('play').innerHTML=svg('pause');tick()}catch(e){if(e.name!=='AbortError')notice(e.message,true)}
}
player.onended=()=>{cursor=0;stop();paint()};
$('play').onclick=()=>play(focus);
$('rewind').onclick=()=>{player.currentTime=cursor=0;paint()};
$('loop').onclick=()=>{loop=!loop;player.loop=loop;$('loop').classList.toggle('active',loop)};
$('speed').onchange=()=>player.playbackRate=Number($('speed').value);
function download(url,name){
  const a=document.createElement('a');a.href=url;a.download=name;a.click();
}
for(const k of ['A','B']){
  $('play'+k).onclick=()=>play(k);
  $('download'+k).onclick=()=>download(tracks[k].url,row.wave+'-'+(k==='A'?'original':take.id.slice(0,8))+'.wav');
  $('wave'+k).onclick=e=>{
    if(!tracks[k])return;
    const running=!player.paused;
    cursor=e.offsetX/e.target.clientWidth*row.samples/48000;
    focus=k;paint();if(running)play(k,true);
  };
}
new ResizeObserver(()=>{draw('A');draw('B')}).observe($('timeline'));
function chooseTake(id){
  if(focus==='B')stop();
  clearTrack('B');
  take=entry.takes.find(x=>x.id===id);
  $('cutBtn').disabled=!take;
  window.renderDelivery?.(take);
  $('hintB').textContent=take?'Загрузка…':'Добавь запись или создай дубль';
  $('takeDb').textContent='';
  $('number').textContent=entry.takes.length+(take&&take.id===entry.published?' · В игре':'');
  $('takeActions').hidden=info.team.me.role!=='owner'||(!take&&!entry.trash?.length);
  $('deleteTake').disabled=!take||entry.selected===take.id;
  $('deleteTake').title=take&&entry.selected===take.id?'Сначала убери дубль из пакета':'Переместить выбранный дубль в корзину';
  $('openTrash').disabled=!entry.trash?.length;
  $('openTrash').textContent='Корзина · '+(entry.trash?.length||0);
  $('takes').innerHTML=entry.takes.map((t,i)=>'<button data-take="'+t.id+'" class="take '+(t===take?'sel':'')+'"><span class="mono">'+String(i+1).padStart(2,'0')+'</span><span class="ellipsis">'+esc(t.source)+'<small>'+time(t.created)+' · '+t.metrics.rms.toFixed(1)+' дБ RMS</small></span><div class="spacer"></div>'+(t.id===entry.selected?'<span class="good">'+svg('check')+'</span>':'')+'</button>').reverse().join('')||'<div class="empty">Здесь появятся варианты записи</div>';
  const scored=entry.takes.filter(t=>t.similarity).sort((a,b)=>b.similarity.cosine-a.similarity.cosine);
  for(const t of scored){
    const tag=$('takes').querySelector('[data-take="'+t.id+'"] .spacer');
    const best=scored.length>1&&t===scored[0]&&t.similarity.cosine>Math.max(0,scored[1].similarity.cosine);
    tag.insertAdjacentHTML('afterend','<b class="mono '+(best?'good':'')+'" title="Сходство тембра">'+percent(t.similarity)+'</b>');
  }
  $('accept').disabled=$('redo').disabled=$('raw').disabled=!take;
  $('accept').innerHTML=svg('check')+(take&&entry.selected===take.id?'Убрать из пакета':'Принять в пакет');
  $('takeName').textContent=take?'Дубль '+(entry.takes.indexOf(take)+1):'Дубль';
  $('sync').textContent=take?num(take.metrics.samples)+' отсч.':'';
  $('takeInfo').innerHTML=take?'<div class="'+(Math.abs(take.ratio-1)>.2?'warn':'')+'">Темп '+take.ratio.toFixed(2)+'× · '+(take.gain>0?'+':'')+take.gain.toFixed(1)+' дБ · сдвиг '+take.offset+' мс</div>До обработки '+(take.raw_ms/1000).toFixed(2)+' с<br>'+esc(take.draft.text):'';
  if(take?.reference){
    const ref=Array.from($('reference').options).find(o=>o.value===take.reference);
    $('takeInfo').innerHTML+='<div>Голос · '+esc(ref?.textContent||'образец')+'</div>';
  }
  if(take){
    const s=take.similarity;
    $('takeInfo').innerHTML+=s?'<div class="report"><b class="good">Сходство тембра · '+percent(s)+'</b><progress max="1" value="'+Math.max(0,s.cosine)+'"></progress>WeSpeaker '+s.cosine.toFixed(3)+' · MECT-B2 '+(s.second?.toFixed(3)??'—')+(s.active_ms<2000?'<div class="warn">Мало звука · '+num(s.active_ms/1000)+' с. Сверь на слух.</div>':'')+'</div>':'<div class="warn">Нет оценки тембра</div>';
  }
  const performanceStyle=take?.source==='ZONOS3-Mini'?take.draft.zonos_style:take?.source==='VoxCPM2'?take.draft.style:'';
  if(performanceStyle)$('takeInfo').innerHTML+='<div>Подача · '+esc(performanceStyle)+'</div>';
  if(take){
    const p=take.profile;
    if(p)$('takeInfo').innerHTML+='<div class="report"><b>'+esc(p.name)+' · '+num(p.percent)+'%</b> по профилю из '+p.samples+' записей'+(p.calibrated!=null?'<br>После калибровки · '+num(p.calibrated)+'%':'')+(p.nearest?'<br>Отрыв от «'+esc(p.nearest)+'» · '+num(p.margin)+' п. п.':'')+(p.warning?'<br><span class="warn">'+esc(p.warning)+'</span>':'')+'</div>';
    if(take.montage)$('takeInfo').innerHTML+='<div>В монтаже правок · '+take.montage.recipe.steps.length+'</div>';
    const made=entry.history?.find(x=>x.target===(take.series||take.id)&&['record','montage','compareImport'].includes(x.kind));
    if(made)$('takeInfo').innerHTML+='<div>Автор · '+esc(made.author.name)+'</div>';
    const points=entry.ranks?.[entry.takes.indexOf(take)];
    if(points!=null)$('takeInfo').innerHTML+='<div title="Слова до 40, голос до 25, подача до 25 и темп до 10">Общая оценка · <b>'+num(points)+'</b> из 100</div>';
  }
  $('recognize').hidden=!take||!info.recognition||!!take.transcript;
  if(take?.transcript){
    const r=take.transcript;
    $('takeInfo').innerHTML+='<div class="report"><b class="'+(r.exact?'good':'warn')+'">'+(r.exact?'✓ Слова совпали':'Проверь слова на слух')+'</b><br>'+esc(r.model)+' · '+esc(r.text)+'<div class="wordlist">'+r.words.map(w=>'<button data-start="'+w.start+'" title="'+w.start.toFixed(2)+'–'+w.end.toFixed(2)+' с">'+esc(w.text)+'</button>').join('')+'</div></div>';
    $('takeInfo').querySelectorAll('[data-start]').forEach(el=>el.onclick=()=>{
      cursor=Math.max(0,+el.dataset.start-.08);play('B',true);
    });
  }
  paint();
  if(take)loadAudio('B',take.id);else{focus='A';paint()}
}
$('takes').onclick=e=>{const el=e.target.closest('[data-take]');if(el)chooseTake(el.dataset.take)};
async function moveTake(id,target,restore){
  await save();
  if(row.id!==id||dirty||entry.conflict)throw Error('Сначала сохрани правки в этой реплике');
  await api(restore?'restoreTake':'trashTake',{id,take:target});
  if(restore&&modalMode==='trash')$('modal').close();
  if(row.id===id){
    await select(id);
    if(restore&&row.id===id&&entry.takes.some(t=>t.id===target))chooseTake(target);
  }
  await Promise.all([search(false),refreshInfo()]);
  notice(restore?'Дубль восстановлен':'Дубль перемещён в корзину этой реплики');
}
$('deleteTake').onclick=async()=>{
  if(!take||take.id===entry.selected)return;
  const id=row.id,target=take.id;
  if(!confirm('Переместить дубль '+(entry.takes.indexOf(take)+1)+' в корзину?\n'+take.source+'\n'+take.draft.text.slice(0,170)+'\n\nЕго можно восстановить. Файлы и опубликованные копии сохранятся.'))return;
  await moveTake(id,target,false);
};
$('openTrash').onclick=()=>{
  const id=row.id;
  modal('trash','Корзина этой реплики','<p class="note">Здесь хранятся удалённые дубли. Восстановленный вариант вернётся в список без автоматического выбора в пакет.</p>'+
    [...entry.trash].reverse().map(t=>'<div class="trashed"><b>'+esc(t.source)+'</b> · '+time(t.created)+'<p>'+esc(t.text)+'</p><button data-restore="'+esc(t.id)+'">Восстановить</button></div>').join(''));
  for(const button of $('modalBody').querySelectorAll('[data-restore]'))button.onclick=()=>moveTake(id,button.dataset.restore,true);
};
$('accept').onclick=async()=>{
  if(!take)return;
  const id=row.id,chosen=entry.selected===take.id?'':take.id;
  await api('choose',{id,take:chosen});
  if(row.id===id){entry.selected=chosen||null;chooseTake(take.id)}
  notice(chosen?'Дубль принят в пакет':'Дубль снят из пакета. Подмена в игре управляется отдельно');
  refreshInfo();search(false);
};
$('raw').onclick=async()=>{
  const blob=await api('audio',{id:row.id,take:take.id,raw:true});
  const url=URL.createObjectURL(blob);download(url,row.wave+'-raw.wav');setTimeout(()=>URL.revokeObjectURL(url),2000)
};
async function record(engine,file){
  const id=row.id;
  await save();
  if(row.id!==id||dirty||entry.conflict)throw Error('Обнови реплику и выбери согласованную версию для записи');
  const params={id,engine,take:take?.id,reference:engine==='Обработка'?(take.reference||''):(file?'':$('reference').value),draft:engine==='Обработка'?take.draft:draft(),settings:{trim:$('trim').checked,fit:$('fit').checked,normalize:$('normalize').checked,offset:Number($('offset').value),gain:Number($('gain').value)}};
  if(Cloud.active(engine)){
    const cloud=Cloud.settings();
    const tag=Cloud.emotionTag();
    if(!Cloud.approve(engine,cloud,[tag?'['+tag+'] '+params.draft.text:params.draft.text]))return;
    params.emotionTag=tag;
    Object.assign(params,{cloud,confirmed:true});
  }
  if(file?.size>64*1024*1024)throw Error('Максимальный размер файла 64 МиБ');
  await api('record',params,file);
  notice('Добавлено в очередь · '+engine);poll();
}
$('generate').onclick=()=>record(Cloud.current()||$('engine').value);
$('redo').onclick=()=>record('Обработка');
$('import').onclick=()=>$('file').click();
$('file').onchange=()=>{const f=$('file').files[0];if(f)record('WAV',f);$('file').value=''};
document.addEventListener('dragover',e=>e.preventDefault());
document.addEventListener('drop',e=>{
  if($('modal').open){e.preventDefault();return}
  e.preventDefault();const f=e.dataTransfer.files[0];if(f&&!$('import').disabled)record('WAV',f);
});
function modal(mode,title,html){
  modalMode=mode;$('modalTitle').textContent=title;$('modalBody').innerHTML=html;
  if(!$('modal').open)$('modal').showModal();
}
$('close').onclick=()=>$('modal').close();
$('modal').onclose=()=>{modalMode='';document.body.append($('notice'))};
$('details').onclick=()=>{
  modal('line','Карточка реплики','<h3>Дубль и метка</h3><code>'+esc(row.wave+'\n'+row.label+'\n'+row.stream+' · '+row.status)+'</code><h3>Субтитры</h3><p>'+esc(row.en)+'</p><p>'+esc(row.ru)+'</p><h3>Источник</h3><code>'+esc([row.archive,row.bank,row.container,row.selector].filter(Boolean).join('\n'))+'</code><p>'+num(row.samples)+' отсчётов · '+sec(row.samples)+'</p><p class="note">Код говорящего из метки — '+esc(row.hint||'не определён')+'. Сверь персонажа и номер варианта на слух.</p>');
};
const states={done:'Готово',running:'В работе',waiting:'В очереди',failed:'Ошибка',cancelled:'Отменено'};
function showJobs(){
  const scroll=$('modal').scrollTop;
  const cards=jobs.map(j=>{
    const jump=j.line?'<button data-line="'+j.line+'" data-winner="'+(j.winner||'')+'">'+(j.winner?'К лучшему дублю':'К реплике')+'</button>':'';
    const open=j.path?'<button data-folder="'+j.key+'">Открыть папку</button>':'';
    const cancel=j.state==='waiting'?'<button data-cancel="'+j.key+'">Отменить</button>':j.state==='running'&&j.stoppable?'<button data-cancel="'+j.key+'" '+(j.stop_requested?'disabled':'')+'>'+(j.stop_requested?'Останавливаю…':'После текущей пробы')+'</button>':'';
    return '<div class="job"><div class="jobTitle"><b>'+esc(j.title)+'</b><span class="'+(j.state==='done'?'good':'warn')+'">'+states[j.state]+'</span></div><p>'+esc(j.message)+'</p>'+(j.path?'<code>'+esc(j.path)+'</code>':'')+'<div class="pair">'+jump+open+cancel+'</div></div>';
  });
  modal('jobs','Очередь студии',cards.join('')||'<p>В этом сеансе ещё нет заданий. Синтез, обработка и сборка пакетов выполняются по очереди.</p>');
  $('modal').scrollTop=scroll;
}
$('jobsBtn').onclick=showJobs;
$('modalBody').onclick=async e=>{
  const d=e.target.dataset;
  if(d.folder!==undefined)await api('folder',{job:d.folder});
  if(d.line){$('modal').close();await select(d.line);if(d.winner&&row.id===d.line)chooseTake(d.winner)}
  if(d.cancel){await api('cancel',{job:d.cancel});poll()}
};
let lastInfo=0;
async function poll(){
  if(busy)return;
  busy=true;
  try{
    const list=await api('jobs'),updated=JSON.stringify(list)!==JSON.stringify(jobs);
    const finished=list.filter(j=>['done','failed','cancelled'].includes(j.state)&&!jobs.some(t=>t.key===j.key&&j.state===t.state));
    jobs=list;
    if(updated&&modalMode==='jobs')showJobs();
    const active=jobs.filter(j=>['waiting','running'].includes(j.state));
    const task=active.find(j=>j.state==='running')||active[0];
    $('running').textContent=active.length;
    $('activity').textContent=task?task.title+' · '+task.message:(jobs[0]?.state==='failed'?'Ошибка обработки · открой очередь':'Студия готова');
    if(finished.length){
      const last=finished[0];
      if(modalMode!=='jobs')notice(last.state==='failed'?'Ошибка · '+last.message:last.message,last.state==='failed');
      if(row&&finished.some(j=>(j.line===row.id||!j.line)&&j.state==='done')){
        const id=row.id;
        const data=await api('line',{id});
        if(row.id===id){
          entry.takes=data.entry.takes;entry.ranks=data.ranks;entry.history=data.entry.history;entry.trash=data.trash;entry.selected=data.entry.selected;
          const target=finished.find(j=>j.line===id&&(j.winner||j.key===entry.takes.at(-1)?.id));
          chooseTake(target?.winner||target?.key||take?.id);
          await window.montageFinished?.(finished);
        }
      }
      if(!finished.some(j=>j.state==='done'&&(!j.line||j.line===row?.id)))await window.montageFinished?.(finished);
      search(false);
    }
    if(finished.length||Date.now()-lastInfo>15000){lastInfo=Date.now();await refreshInfo()}
  }catch(e){$('activity').textContent='Нет связи со студией'}finally{busy=false}
}
$('buildBtn').onclick=async()=>{
  await save();await refreshInfo();
  const saved=Object.entries(await api('exports')).reverse();
  const inputs=Object.entries(info.packages).map(([archive,n])=>({archive,label:'Принятые · '+archive+' · '+n+' шт.'}));
  for(const [previous,archive] of saved){
    const date=new Date(Number(previous.split('-')[0])*1000).toLocaleString('ru-RU');
    inputs.push({archive,previous,label:date+' · '+archive+' · '+previous.slice(-8)});
  }
  const formats={
    victory:['VIctory · mods/models','Помести папку с model.json в mods/models активного профиля и включи пакет через F1 → Mods.'],
    overlay:['Mandy / Kuma · --overlay','Передай gta6rt путь к папке overlay через --overlay. Переменная LEONIDA_WRITE_DIR имеет приоритет.'],
    game:['Ravana / LARP / ReVIctory · копия игры','В папке Game будет только изменённый архив с игровым путём. Перенеси его в отдельную полную копию игры. В папку mods этот архив не кладут.'],
    vise:['VISE VFS · mods/g · эксперимент','Для сборок с vise-vfs.asi и allow_rpf_overrides=true. Положи g/ в mods_dir VISE. Проверь в vise.log, проходит ли чтение RPF через g:/.'],
    portable:['Переносной VVP · все четыре формата','Включает изменения и утилиту voice-pack.exe. Из чистой игры той же версии получатель соберёт любой из четырёх форматов без установки студии.']
  };
  modal('build','Сборка пакета','<h3>Источник</h3><select id="target" aria-label="Источник сборки"></select><p id="sourceHint"></p>'+
    '<button id="validate" class="wide">Проверить AWC без копии RPF</button><h3>Формат пакета</h3>'+
    '<select id="packFormat" aria-label="Формат пакета"></select><p id="packHint"></p><code id="packPath"></code><p id="cost"></p>'+
    '<label class="check"><input type="checkbox" id="confirm">Создать отдельный пакет в exports</label><button class="wide primary" id="full" disabled>Собрать и проверить пакет</button>');
  inputs.forEach(({label},i)=>$('target').add(new Option(label,String(i))));
  for(const [k,[label]] of Object.entries(formats))$('packFormat').add(new Option(label,k));
  if(!inputs.length){$('target').disabled=true;$('target').add(new Option('Нет принятых дублей'));$('confirm').disabled=true}
  const input=()=>inputs[$('target').selectedIndex];
  $('packFormat').onchange=$('target').onchange=()=>{
    const format=$('packFormat').value,item=input();
    const archive=item?.archive;
    $('sourceHint').textContent=!item?'Открой запись и нажми «Принять в пакет».':item.previous?'Ранее собранный пакет VIctory. Последние правки проекта сюда не войдут.':'В сборку войдут все принятые дубли этого архива.';
    $('validate').hidden=!item||!!item.previous;
    $('packHint').textContent=formats[format][1];
    $('packPath').textContent=!archive?'':format==='portable'?'voice.vvp + voice-pack.exe':format==='victory'?'model.json + '+archive.split('/').pop():({overlay:'overlay/',vise:'mods/g/',game:'Game/'})[format]+archive;
    $('cost').textContent=!item?'':(format==='portable'&&item.previous?'Нужен объём под различия и утилиту.':'Под копию RPF потребуется около '+(archive==='audio.rpf'?'27':'19')+' ГиБ'+(format==='portable'?' временно, плюс место под различия.':'.'))+' Исходники игры останутся без изменений.';
    $('confirm').checked=false;$('full').disabled=true;
  };
  $('target').onchange();
  $('confirm').onchange=()=>$('full').disabled=!$('confirm').checked;
  for(const name of ['validate','full'])$(name).onclick=async()=>{
    $(name).disabled=true;
    const {archive,previous}=input();
    try{await api('build',{archive,previous,format:$('packFormat').value,full:name==='full'});await poll();showJobs()}
    catch(e){if($(name))$(name).disabled=false;throw e}
  }
};
$('prefsBtn').onclick=async()=>{
  await refreshInfo();
  modal('prefs','Студия и файлы','<p>'+num(info.total)+' строк индекса · '+num(info.unique)+' с однозначным совпадением</p><h3>Локальные модели</h3>'+Object.entries(info.models).map(([m,status])=>'<p><b>'+m+'</b><br><span class="'+(status.startsWith('OK')?'good':'warn')+'">'+esc(status)+'</span></p>').join('')+'<h3>Файлы проекта</h3><code>'+esc(info.root)+'</code><button class="wide" data-folder="">Открыть каталог</button><p class="note">Черновики, все версии WAV и выбранные дубли сохраняются на диске. Сборки лежат в exports. Скопируй готовую папку с model.json в mods/models активного профиля VIctory, включи её в F1 → Mods и перезапусти игру.</p><h3>Клавиши</h3><p>Пробел — воспроизведение · A / B — дорожки · ↑ / ↓ — реплики · / — поиск</p><button class="wide" id="stop">Завершить работу студии</button>');
  $('stop').onclick=async()=>{await save();await api('stop');clearInterval(pollTimer);stop();modal('closed','Студия закрыта','<p>Можно закрыть вкладку. Для нового сеанса запусти Voice Studio.</p>');$('close').hidden=true;$('modal').oncancel=e=>e.preventDefault()};
};
document.addEventListener('keydown',e=>{
  if(e.ctrlKey||e.metaKey||e.altKey||$('modal').open||['INPUT','TEXTAREA','SELECT'].includes(e.target.tagName))return;
  if(e.code==='Space'){e.preventDefault();play(focus)}
  if(e.code==='KeyA')play('A');
  if(e.code==='KeyB')play('B');
  if(e.code==='Slash'){e.preventDefault();$('query').focus()}
  if(e.key==='ArrowDown'||e.key==='ArrowUp'){
    e.preventDefault();
    let i=rows.findIndex(x=>x.row.id===row.id);
    i=i<0?0:i+(e.key==='ArrowDown'?1:-1);
    if(rows[i])select(rows[i].row.id).then(()=>$('rows').children[i]?.scrollIntoView({block:'nearest'}));
    else if(i<0&&offset>0){offset=Math.max(0,offset-70);search(false,'last')}
    else if(i>=rows.length&&offset+rows.length<total){offset+=70;search(false,'first')}
  }
});
let pollTimer;
async function boot(){
  if(!token){window.requestLogin();return}
  await refreshInfo();
  await refreshVoices();
  for(const b of info.banks)$('bank').add(new Option(b.replace('audio/sfx/story000.',''),b));
  if(info.team.me.role==='owner')$('filter').add(new Option('Есть удалённые','trash'));
  let saved;
  try{saved=JSON.parse(localStorage.getItem('voiceStory'))}catch{}
  $('storyOrder').value=saved?.order||'story';$('chapter').value=saved?.chapter||'';
  $('direct').checked=!!saved?.direct;missions(saved?.group);
  await search(true,'first',saved?localStorage.getItem('line')||'':'');
  if(!row)await select(info.initial);
  $('rows').querySelector('.sel')?.scrollIntoView({block:'nearest'});
  await poll();pollTimer=setInterval(poll,1200);
}
window.addEventListener('DOMContentLoaded',boot);
$('recognize').onclick=async()=>{
  await api('recognize',{id:row.id,take:take.id});
  notice('Проверяю речь через GigaAM v4');poll();
};
async function refreshVoices(selected=$('reference').value){
  const voices=await api('voices');
  const box=$('reference');
  while(box.options.length>2)box.remove(2);
  for(const v of voices)box.add(new Option(v.name,v.id));
  await window.refreshProfiles?.(selected);
  box.value=selected;
  return voices;
}
const preview=new Audio();
$('modal').addEventListener('close',()=>{preview.pause();if(preview.src)URL.revokeObjectURL(preview.src)});
$('voices').onclick=async()=>{
  const voices=await refreshVoices();
  modal('voices','Библиотека голосов','<p>Выбери один чистый голос без музыки на 1–30 секунд. Нужен записи, на которые у тебя есть разрешение. Образец останется выбранным при смене реплики.</p>'+
    voices.map(v=>'<div class="job"><div class="jobTitle"><b>'+esc(v.name)+'</b><span class="mono muted">'+esc(v.wave)+'</span></div><div class="pair"><button data-preview="'+v.id+'">Послушать</button><button data-voice="'+v.id+'">Выбрать</button></div></div>').join('')+
    '<h3>Добавить образец</h3><input id="voiceName" maxlength="72" placeholder="Например, Анна · спокойная речь"><div class="pair"><button id="saveOriginal">Из оригинала</button><button id="saveDub" '+(take?'':'disabled')+'>Из дубля</button></div><p class="note">Для своего WAV сначала импортируй запись как дубль. В библиотеке сохранится обработанный вариант.</p>');
  $('voiceName').value=$('actor').value;
  document.querySelectorAll('[data-preview]').forEach(el=>el.onclick=async()=>{
    stop();preview.pause();if(preview.src)URL.revokeObjectURL(preview.src);
    const blob=await api('audio',{voice:el.dataset.preview,id:row.id,take:''});
    preview.src=URL.createObjectURL(blob);await preview.play();
  });
  document.querySelectorAll('[data-voice]').forEach(el=>el.onclick=()=>{
    $('reference').value=el.dataset.voice;$('modal').close();
  });
  for(const key of ['saveOriginal','saveDub'])$(key).onclick=async()=>{
    const v=await api('voice',{id:row.id,take:key==='saveOriginal'?'':take.id,name:$('voiceName').value});
    await refreshVoices(v.id);$('modal').close();notice('Добавлен образец · '+v.name);
  };
};
$('batch').onclick=async()=>{
  await save();await refreshInfo();
  const provider=Cloud.current();
  const remote=provider?Cloud.settings():null;
  const canAct=provider==='ElevenLabs'&&['eleven_v3','eleven_v4','eleven_v4_turbo'].includes(remote?.model);
  const sources={...info.models};
  if(provider)sources[provider]='OK';
  const options=Object.keys(sources).map(m=>'<label class="check"><input type="checkbox" class="batchModel" value="'+esc(m)+'" '+(sources[m].startsWith('OK')?(m===(provider||$('engine').value)?'checked':''):'disabled')+'>'+esc(m)+'</label>').join('');
  const reference=$('reference').value;
  modal('batch','Серия и подбор дублей','<p>Выбери модели. За один круг каждая запишет по одному дублю для каждой выбранной строки.</p>'+
    '<p class="note">Qwen3-TTS использует выбранный образец или оригинал каждой реплики. Текстовое описание подачи не применяется.</p>'+
    '<div class="pair">'+options+'</div>'+
    (canAct?'<label class="check"><input type="checkbox" id="batchEmotion" checked>Определить подачу каждой реплики на этом компьютере</label><p class="note">Один голос для всей серии. Выбери реплики одного персонажа. Анализ выполняется до подтверждения оплаты.</p>':'')+
    (provider?'<p class="note">'+esc(provider+' · '+remote.model+' · '+remote.voice)+'<br>Один платный запрос на строку. Внешний синтез отключает повторный подбор. Профиль проверяется локально.</p>':'')+
    '<label class="check castCheck"><input type="checkbox" id="cast">Подобрать лучший дубль и повторять слабые пробы</label>'+
    '<div id="castPanel" hidden><div class="pair">'+
      '<label>До кругов<input type="number" id="rounds" min="1" max="6" value="3"></label>'+
      '<label>Баллы из 100<input type="number" id="goal" value="80" min="0" max="100"></label>'+
      '<label>Тембр, % от<input type="number" id="floor" value="35" min="0" max="100"></label></div>'+
      '<p class="note">Завершаем после круга, в котором хотя бы одна проба прошла оба порога и GigaAM подтвердил слова. 0 баллов запускает все круги. Каждая следующая проба меняет начальное число ZONOS3-Mini. У VoxCPM2 новый вариант при каждом запуске. Все варианты остаются черновиками.</p></div>'+
    '<h3>Реплики текущей страницы</h3><p class="note">Образец · '+esc($('reference').selectedOptions[0]?.textContent)+'<br>Используются текст и подача каждой реплики. Параметры подгонки общие. В очередь помещается до 100 заданий.</p>'+
    '<div class="pair"><button id="emptyOnly">Без дублей</button><button id="clearAll">Снять все</button></div><div id="series"></div><button class="primary wide" id="enqueue">В очередь</button>');
  const candidates=rows.map(x=>x.row.id===row.id?{row,draft:draft(),takes:entry.takes.length}:x).filter(x=>x.row.status==='single'&&(x.draft?.text??clean(x.row.ru)).trim());
  $('series').innerHTML=candidates.map((x,i)=>'<label class="check"><input class="batchLine" type="checkbox" value="'+i+'" '+(x.row.id===row.id?'checked':'')+'><span><span class="mono muted">'+esc(x.row.wave)+' · '+sec(x.row.samples)+'</span><br>'+esc(x.draft?.text??clean(x.row.ru))+'</span></label>').join('')||'<p>Нет доступных реплик с текстом</p>';
  const all=selector=>Array.from(document.querySelectorAll(selector));
  const checked=()=>all('.batchLine:checked').map(el=>candidates[+el.value]);
  const engines=()=>all('.batchModel:checked').map(el=>el.value);
  let preparing=false;
  const count=()=>{
    if(preparing)return;
    const external=engines().includes(provider);
    if(canAct)$('batchEmotion').disabled=!external;
    $('cast').disabled=external;
    if(external)$('cast').checked=false;
    const casting=$('cast').checked,m=engines().length,k=checked().length;
    $('castPanel').hidden=!casting;
    const valid=!casting||['rounds','goal','floor'].every(id=>$(id).value&&$(id).checkValidity());
    const n=k*(casting?1:m),max=k*m*(casting?Number($('rounds').value):1);
    $('enqueue').textContent='В очередь · '+n+(casting?'   /   до '+num(max)+' дубл.':'');
    $('enqueue').disabled=!m||!n||n>100||!valid;
  };
  $('emptyOnly').onclick=()=>{all('.batchLine').forEach(el=>el.checked=!candidates[+el.value].takes);count()};
  $('clearAll').onclick=()=>{all('.batchLine').forEach(el=>el.checked=false);count()};
  all('.batchModel,.batchLine,#cast,#rounds,#goal,#floor').forEach(el=>el.oninput=count);count();
  $('enqueue').onclick=async()=>{
    const batch=checked(),models=engines(),button=$('enqueue'),tags=new Map();
    preparing=button.disabled=true;
    if(models.includes(provider)){
      let approved=false;
      const inputs=all('#modalBody input:enabled,#modalBody button:enabled');
      inputs.forEach(el=>el.disabled=true);
      try{
        if(canAct&&$('batchEmotion').checked){
          for(const [i,x] of batch.entries()){
            button.textContent='Анализ подачи · '+(i+1)+' / '+batch.length;
            const {tag}=await api('emotion',{id:x.row.id});
            if(!button.isConnected||!$('modal').open)return;
            tags.set(x.row.id,tag);
          }
        }
        approved=Cloud.approve(provider,remote,batch.map(x=>{
          const tag=tags.get(x.row.id);
          return (tag?'['+tag+'] ':'')+(x.draft?.text??clean(x.row.ru));
        }));
        if(!approved)return;
      }finally{
        if(!approved&&button.isConnected&&$('modal').open){
          inputs.forEach(el=>el.disabled=false);
          preparing=false;count()
        }
      }
    }
    const settings={trim:$('trim').checked,fit:$('fit').checked,normalize:$('normalize').checked,offset:Number($('offset').value),gain:Number($('gain').value)};
    const casting=$('cast').checked?{engines:models,rounds:+$('rounds').value,target:+$('goal').value,voice_min:+$('floor').value}:null;
    let n=0;
    try{
      for(const x of batch)for(const engine of (casting?[models[0]]:models)){
        const d=x.draft||{text:clean(x.row.ru)};
        await api('record',{id:x.row.id,engine,draft:d,settings,reference,casting,...(engine===provider?{cloud:remote,confirmed:true,emotionTag:tags.get(x.row.id)||''}:{})});
        n++;
      }
    }finally{
      await poll();if(modalMode==='batch')showJobs();notice('Добавлено заданий · '+n)
    }
  };
};

function percent(s){return s?num(Math.round(1000*Math.max(0,s.cosine))/10)+'%':'—'}
$('matchBtn').onclick=async()=>{
  await save();
  const all=await api('matches');
  modal('match','Сходство с оригиналом','<p>WeSpeaker сравнивает тембр двух записей. 100% означает совпадение направления слепков, отрицательные значения показаны как 0%. Это ориентир для прослушивания. Язык, фон и эмоции влияют на результат. Второе мнение даёт MECT-B2.</p>'+
    '<div class="pair"><select id="sort"><option value="low">Сначала слабые</option><option value="high">Сначала похожие</option><option value="best">Лучший по тембру</option><option value="top">Три лучших на реплику</option><option value="actor">Близость к профилю</option><option value="short">Мало звука</option><option value="check">Проверить слова</option><option value="package">Приняты в пакет</option></select><input id="matchQuery" placeholder="Персонаж, модель, текст…"></div>'+
    '<div class="pair"><button id="csv">Скачать CSV</button><button id="rescore">Оценить пропуски</button></div><p id="stat"></p><div id="ranking"></div><button id="more" class="wide">Показать ещё</button>');
  let subset,index;
  const rank=t=>t.similarity?.cosine??-2;
  function show(){
    const part=subset.slice(index,index+50);
    $('ranking').insertAdjacentHTML('beforeend',part.map(t=>'<button class="matchRow" data-jump="'+t.id+'"><span class="mono good">'+percent(t.similarity)+'</span><span class="ellipsis">'+esc(t.text)+'<small>'+esc(t.actor||t.wave)+' · '+esc(t.source)+' #'+t.num+(t.chosen?' · принят':'')+'</small>'+(t.profile?'<small>'+esc(t.profile.name)+' · '+num(t.profile.percent)+'% по профилю</small>':'')+'</span><span class="spacer"></span><span>'+num(t.rank)+' / 100<small class="'+(t.exact?'good':'warn')+'">'+(t.similarity?.active_ms<2000?'Короткая · ':'')+(t.exact?'Слова ✓':t.exact===false?'Слова ≠':'Слова —')+'</small></span></button>').join(''));
    index+=part.length;
    $('more').hidden=index>=subset.length;
  }
  function filter(){
    const q=$('matchQuery').value.toLowerCase(),mode=$('sort').value;
    subset=all.filter(t=>(!q||[t.actor,t.source,t.wave,t.text,t.profile?.name].join(' ').toLowerCase().includes(q))&&
      (mode!=='short'||t.similarity?.active_ms<2000)&&(mode!=='check'||!t.exact)&&(mode!=='package'||t.chosen));
    subset.sort((a,b)=>(rank(a)-rank(b))*(mode==='high'||mode==='best'?-1:1));
    if(mode==='actor')subset=subset.filter(t=>t.profile).sort((a,b)=>a.profile.percent-b.profile.percent);
    if(mode==='top'){
      const count=new Map();
      subset.sort((a,b)=>a.wave.localeCompare(b.wave)||Number(!!b.exact)-Number(!!a.exact)||b.rank-a.rank);
      subset=subset.filter(t=>{const k=(count.get(t.line)||0)+1;count.set(t.line,k);return k<=3});
    }
    if(mode==='best'){
      const seen=new Set();
      subset=subset.filter(t=>t.similarity&&!seen.has(t.line)&&seen.add(t.line)).reverse();
    }
    $('stat').textContent='Дублей в выборке · '+num(subset.length)+' из '+num(all.length);
    index=0;$('ranking').replaceChildren();show();
  }
  $('sort').onchange=$('matchQuery').oninput=filter;$('more').onclick=show;filter();
  $('ranking').onclick=async e=>{
    const t=all.find(t=>t.id===e.target.closest('[data-jump]')?.dataset.jump);
    if(!t)return;
    $('modal').close();await select(t.line);if(row.id===t.line)chooseTake(t.id);
  };
  $('rescore').onclick=async()=>{await api('score');$('modal').close();poll()};
  $('csv').onclick=()=>{
    const quote=s=>'"'+String(s??'').replace(/^\s*[=+@-]/,"'$&").replaceAll('"','""')+'"';
    const data=['Метка;Персонаж;Дубль;Источник;Сходство;WeSpeaker;MECT-B2;Звук мс;Слова совпали;Принят;Текст;ID;Баллы;Профиль;Сходство с профилем;Калибровка',...subset.map(t=>[t.wave,t.actor,t.num,t.source,percent(t.similarity),t.similarity?.cosine,t.similarity?.second,t.similarity?.active_ms,t.exact,t.chosen,t.text,t.id,t.rank,t.profile?.name,t.profile?.percent,t.profile?.calibrated].map(v=>typeof v==='number'?String(v).replace('.',','):quote(v)).join(';'))];
    const url=URL.createObjectURL(new Blob(['\uFEFF',data.join('\r\n')],{type:'text/csv;charset=utf-8'}));
    download(url,'voice-studio.csv');setTimeout(()=>URL.revokeObjectURL(url),2000);
  };
};
// Downloads stay independent of the dialog lifetime. Only the local owner gets this control.
let modelView=0;
$('modelLibrary').onclick=async()=>{
  const token=++modelView;
  modal('models','Локальные модели','<p>Проверяем файлы на диске…</p>');
  const active=()=>token===modelView&&modalMode==='models'&&$('modal').open;
  const size=n=>n>=1073741824?(n/1073741824).toFixed(2)+' ГиБ':(n/1048576).toFixed(1)+' МиБ';
  async function show(request={}){
    const data=await api('models',request);
    if(!active())return;
    const job=data.job,busy=job?.active;
    const button=(action,m,label)=>'<button data-op="'+action+'" data-model="'+esc(m.id)+'" '+(busy?'disabled':'')+'>'+label+'</button>';
    const progress=job?'<div class="modelJob"><b>'+esc(data.items.find(m=>m.id===job.id)?.name||'')+'</b><p class="'+(job.error?'warn':'note')+'">'+esc(job.message)+'</p>'+
      (busy&&job.total?'<progress max="'+job.total+'" value="'+job.done+'"></progress><small>'+size(job.done)+' из '+size(job.total)+'</small>':'')+'</div>':'';
    const cards=data.items.map(m=>{
      const ready=!m.needed&&!m.runtime;
      return '<section class="modelCard"><div class="heading"><b>'+esc(m.name)+'</b><small class="'+(ready?'good':'muted')+'">'+(ready?'Установлено':m.needed?size(m.needed):'Веса на диске')+'</small></div>'+
        (m.runtime?'<p class="note">'+esc(m.runtime)+' · docs/'+esc(m.guide)+'.md</p>':'')+
        '<div class="modelButtons">'+(m.needed?button('install',m,'Скачать · '+size(m.needed)):button('verify',m,'Проверить SHA-256'))+
        (m.canSetup?button('runtime',m,'Установить окружение'):'')+'</div></section>';
    });
    const panel=$('modalBody');
    const scroll=$('modal').scrollTop;
    panel.innerHTML='<p class="note">Свободно '+size(data.free)+'. Загружай только нужные модели. Размеры указаны без окружений. Для облачной записи локальный синтез необязателен.</p>'+progress+cards.join('')+
      '<p class="note">Для работы со звуком нужен FFmpeg. Окружения Python устанавливаются через uv. Скачивание продолжится, если закрыть это окно и оставить студию запущенной.</p>';
    $('modal').scrollTop=scroll;
    for(const btn of panel.querySelectorAll('[data-model]'))btn.onclick=async()=>{
      const action=btn.dataset.op,m=data.items.find(x=>x.id===btn.dataset.model);
      if(action==='install'&&!confirm(m.name+' · '+size(m.needed)+'\n\nИсточник: '+m.source+'\n\nСкачать недостающие файлы и проверить SHA-256?'))return;
      if(action==='runtime'&&!confirm(m.name+'\n\nЧерез uv будут установлены Python 3.12, PyTorch для CPU и пакеты из PyPI, PyTorch и GitHub. Нужно от 6 ГиБ свободного места. Продолжить?'))return;
      panel.querySelectorAll('button').forEach(el=>el.disabled=true);
      try{await show({action,id:m.id,confirmed:true})}
      catch(e){notice(e.message,true);if(active())await show()}
    };
    if(busy)setTimeout(()=>{if(active())show().catch(e=>notice(e.message,true))},900);
    else await refreshInfo();
  }
  await show();
};

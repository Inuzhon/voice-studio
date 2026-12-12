'use strict';
(() => {
  const request = (action, data = {}) => api('profiles', {action, ...data});
  const title = p => [p.name, p.state, p.emotion].filter(Boolean).join(' · ');
  const percent = n => Number(n).toFixed(1).replace('.', ',') + '%';
  const audioKey = s => s.voice ? 'v'+s.voice : s.id+'/'+(s.take || '');
  const duration = ms => (ms/1000).toFixed(1).replace('.', ',')+' с';
  let profiles=[], library=[], page=[], current, changedProfile=false, revision=0, previewId=0;
  let activeTab='line', chosen=new Set(), candidates=[], manual=null, waiting=false;
  const dialog=$('modal');
  const opened = () => dialog.open && modalMode==='profiles';
  const stopSample = () => { ++previewId; preview.pause(); if(preview.src)URL.revokeObjectURL(preview.src); };
  dialog.addEventListener('close',()=>{++previewId; dialog.classList.remove('vp-open')});
  const beforeClose=e=>{
    if(!opened())return;
    if(waiting || (changedProfile&&!confirm('Закрыть без сохранения изменений профиля?'))){
      e.preventDefault();e.stopImmediatePropagation();
      if(waiting)notice('Дождись завершения анализа');
    }
  };
  dialog.addEventListener('cancel',beforeClose);
  $('close').addEventListener('click',beforeClose,true);

  window.refreshProfiles = async function(selected=$('reference').value) {
    const seq=++revision;
    let list;
    try { list=await request('list'); }
    catch(e){notice('Профили недоступны · '+e.message,true);return;}
    if(seq!==revision) return;
    profiles=list;
    const select=$('reference');
    select.querySelectorAll('option[value^="profile:"]').forEach(o=>o.remove());
    for(const p of list) select.add(new Option('Профиль · '+title(p),'profile:'+p.id));
    if([...select.options].some(o=>o.value===selected))select.value=selected;
  };

  function blank() {
    return {id:'', name:$('actor').value.trim(),state:'',emotion:'',samples:[],pinned:null};
  }
  function selectedProfile(id) {
    current=structuredClone(profiles.find(p=>p.id===id) || blank());
    manual=current.samples[current.pinned]?.hash || null;
    chosen.clear();
    changedProfile=false;
    render();
  }
  function changedForm() {
    changedProfile=true;
    report();
    actions();
  }
  function actions() {
    $('vpSave').disabled=waiting || !current.name.trim() || current.samples.length<2 || !changedProfile;
    $('vpSave').textContent=current.id?'Сохранить версию':'Создать профиль';
    for(const id of ['vpApply','vpBatch','vpMeasure'])$(id).disabled=waiting||changedProfile||!current.id;
    $('vpMeasure').hidden=!take;
    $('vpCount').textContent=current.samples.length+' / 24';
    const n=chosen.size;
    $('vpAdd').textContent=n?'Добавить · '+n:'Добавить выбранные';
    $('vpAdd').disabled=waiting||!n||current.samples.length+n>24;
    $('vpAll').disabled=waiting;
  }
  function render() {
    const p=current;
    const options=profiles.map(x=>'<option value="'+esc(x.id)+'">'+esc(title(x))+' · '+x.samples.length+'</option>').join('');
    modal('profiles','Профили голосов',
      '<div class="vp"><div class="vp-bar"><select id="vpSelect" aria-label="Выбрать профиль"><option value="">Новый профиль</option>'+options+'</select>'+
      '<button id="vpNew">+ Новый</button><button id="vpSave" class="primary"></button></div>'+
      '<fieldset id="vpForm"><div class="vp-identity">'+
      '<label>Персонаж<input id="vpName" maxlength="72" placeholder="Имя"></label>'+
      '<label>Состояние<input id="vpState" maxlength="48" placeholder="Например, после бега"></label>'+
      '<label>Эмоция<input id="vpEmotion" maxlength="48" placeholder="Сдержанный гнев"></label></div>'+
      '<div class="vp-columns"><section class="vp-pool"><div class="vp-tabs">'+
      '<button data-pool="line">Реплика</button><button data-pool="page">Страница</button><button data-pool="voices">Библиотека</button></div>'+
      '<input type="search" id="vpQuery" placeholder="Найти запись…" aria-label="Найти запись">'+
      '<div id="vpCandidates" class="vp-scroll"></div><div class="vp-bar"><button id="vpAll">Выбрать всё</button><button id="vpAdd"></button></div></section>'+
      '<section class="vp-collection"><div class="heading"><b>Образцы голоса</b><em id="vpCount"></em></div>'+
      '<div id="vpSamples" class="vp-scroll"></div><label>Для синтеза<select id="vpPin"></select></label></section></div></fieldset>'+
      '<div id="vpStatus" role="status"></div><div id="vpReport"></div><div id="vpResult"></div>'+
      '<div class="vp-bar vp-footer"><button id="vpMeasure">Сравнить с дублем</button><div class="spacer"></div><button id="vpApply">Выбрать голос</button><button class="primary" id="vpBatch">Для серии</button></div></div>');
    dialog.classList.add('vp-open');
    $('vpSelect').value=p.id;
    $('vpSelect').onchange=e=>{
      if(changedProfile&&!confirm('Отменить несохранённые изменения профиля?')) { e.target.value=p.id;return; }
      stopSample();selectedProfile(e.target.value);
    };
    $('vpNew').onclick=()=>{ $('vpSelect').value='';$('vpSelect').dispatchEvent(new Event('change')); };
    for(const [id,key] of [['vpName','name'],['vpState','state'],['vpEmotion','emotion']]) {
      $(id).value=p[key];
      $(id).oninput=e=>{p[key]=e.target.value;changedForm()};
    }
    $('vpPin').onchange=e=>{manual=e.target.value||null;changedForm()};
    document.querySelectorAll('[data-pool]').forEach(b=>b.onclick=()=>{
      activeTab=b.dataset.pool; $('vpQuery').value=''; renderPool();
    });
    $('vpQuery').oninput=renderPool;
    $('vpAll').onclick=()=>{
      const visible=[...$('vpCandidates').querySelectorAll('input:not(:disabled)')];
      const select=!visible.every(b=>b.checked);
      for(const b of visible){
        if(select && chosen.size+current.samples.length>=24)break;
        b.checked=select;b.dispatchEvent(new Event('change'));
      }
    };
    $('vpAdd').onclick=addSelected;
    $('vpSave').onclick=saveProfile;
    $('vpApply').onclick=()=>apply(false);
    $('vpBatch').onclick=()=>apply(true);
    $('vpMeasure').onclick=measure;
    renderSamples();renderPool();report();actions();
  }

  function report() {
    const p=current,c=p.calibration;
    $('vpResult').textContent='';
    if(!c||changedProfile){
      $('vpReport').innerHTML='<p class="note">Добавь 2–24 записи одного персонажа по 1–30 с. Для калибровки нужно хотя бы пять разных реплик. После сохранения каждый образец сравнивается с остальными. Одинаковое имя у разных состояний одного персонажа исключает их из чужих голосов.</p>';
      return;
    }
    const metric=(label,value)=>'<div><small>'+label+'</small><b>'+value+'</b></div>';
    const near=p.nearest.map(([name,score])=>esc(name)+' '+percent(score)).join(' · ');
    $('vpReport').innerHTML='<div class="vp-stats">'+
      metric('Медиана · без себя',percent(c.median))+
      metric('Свои · 10–90%',percent(c.low)+' – '+percent(c.high))+
      metric('Чужие · 90%',c.foreign==null?'—':percent(c.foreign))+
      metric('Активный звук',duration(p.samples.reduce((sum,s)=>sum+s.ms,0)))+'</div>'+
      '<p class="'+(c.warning?'warn':'good')+'">'+esc(c.warning||'Калибровка доступна')+'</p>'+
      (near?'<p>Ближайшие профили · '+near+'</p>':'')+
      '<details><summary>Как читать оценку · версия '+p.revision+'</summary><p>У каждого образца указан результат сравнения с остальными записями профиля. Послушай самые низкие оценки. Выбранная запись передаёт тембр синтезатору, весь профиль служит для оценки. Условная шкала от 0 до 100 идёт от верхней границы чужих голосов до своей медианы. На точность влияют язык и подача.</p></details>';
  }
  async function listen(source,button) {
    const wasPlaying=!preview.paused&&button.classList.contains('vp-playing');
    stopSample();
    document.querySelectorAll('.vp-playing').forEach(el=>el.classList.remove('vp-playing'));
    if(wasPlaying)return;
    const seq=previewId;
    stop();
    const data=await api('audio',{id:source.id||'',take:source.take||'',voice:source.voice||undefined});
    if(seq!==previewId||!opened())return;
    preview.src=URL.createObjectURL(data);
    button.classList.add('vp-playing');
    preview.onended=()=>button.classList.remove('vp-playing');
    await preview.play();
  }
  function playButton() {return '<button class="icon vp-listen" type="button" aria-label="Прослушать или остановить">'+svg('play')+'</button>'}
  function renderPool() {
    const q=$('vpQuery').value.trim().toLowerCase();
    document.querySelectorAll('[data-pool]').forEach(b=>b.classList.toggle('active',b.dataset.pool===activeTab));
    const pool=candidates.filter(x=>x.pool===activeTab && (x.name+' '+x.desc).toLowerCase().includes(q));
    const container=$('vpCandidates');
    container.innerHTML=pool.map(x=>{
      const added=current.samples.some(s=>audioKey(s.source)===x.key);
      return '<div class="vp-sound">'+playButton()+'<label>'+
        '<input type="checkbox" '+(chosen.has(x.key)||added?'checked ':'')+(added?'disabled ':'')+'>'+
        '<span>'+esc(x.name)+'<small>'+esc(x.desc)+'</small></span></label></div>';
    }).join('')||'<p class="note">Нет записей. Выбери другой источник или измени поиск.</p>';
    [...container.children].forEach((el,i)=>{
      const x=pool[i]; if(!x)return;
      el.querySelector('button').onclick=e=>listen(x.source,e.currentTarget);
      el.querySelector('input').onchange=e=>{
        if(e.target.checked&&chosen.size+current.samples.length>=24){
          e.target.checked=false;notice('В одном профиле до 24 записей',true);return;
        }
        if(e.target.checked)chosen.add(x.key);else chosen.delete(x.key);
        actions();
      };
    });
  }
  function renderSamples() {
    const samples=current.samples;
    const box=$('vpSamples');
    box.innerHTML=samples.map((s,i)=>{
      const score=!changedProfile&&current.loo?percent(current.loo[i]):'';
      return '<div class="vp-sound">'+playButton()+'<div class="vp-item"><b>'+esc(s.label)+'</b>'+
        '<small>'+duration(s.ms)+' '+(score?' · '+score:'')+(!changedProfile&&current.chosen===i?' · для синтеза':'')+'</small>'+
        '<input placeholder="Пометка об исполнении" maxlength="96" aria-label="Пометка образца"></div>'+
        '<button class="icon vp-remove" title="Убрать из профиля" aria-label="Убрать из профиля">'+svg('close')+'</button></div>';
    }).join('')||'<p class="note">Отметь образцы слева и добавь их в профиль. Сначала послушай, нет ли второго голоса или музыки.</p>';
    [...box.children].forEach((el,i)=>{
      const s=samples[i];if(!s)return;
      el.querySelector('input').value=s.source.note||'';
      el.querySelector('input').oninput=e=>{s.source.note=e.target.value;changedForm()};
      el.querySelector('.vp-listen').onclick=e=>listen(s.source,e.currentTarget);
      el.querySelector('.vp-remove').onclick=()=>{
        if(manual===s.hash)manual=null;
        samples.splice(i,1);changedForm();renderSamples();renderPool();
      };
    });
    $('vpPin').replaceChildren(new Option('Автоматически · близкий к профилю',''));
    for(const s of samples)$('vpPin').add(new Option(s.label+(s.source.note?' · '+s.source.note:''),s.hash));
    $('vpPin').value=manual||'';
  }
  function lock(value,message=''){
    waiting=value;
    $('vpForm').disabled=value;$('vpSelect').disabled=value;$('vpNew').disabled=value;
    $('vpStatus').textContent=message;
    actions();
  }
  async function addSelected(){
    const next=[...chosen].map(k=>candidates.find(c=>c.key===k)).filter(Boolean);
    const p=current, errors=[];
    stopSample();lock(true);
    try {
      for(let i=0;i<next.length&&opened()&&p===current;i++){
        const x=next[i];
        $('vpStatus').textContent='Анализ · '+(i+1)+' из '+next.length+' · '+x.name;
        try {
          const s=await request('prepare',{source:x.source});
          if(!p.samples.some(item=>item.hash===s.hash)){p.samples.push(s);changedProfile=true}
          else errors.push('Эта запись уже включена');
        }catch(e){errors.push(x.name+' · '+e.message)}
        if(p===current)chosen.delete(x.key);
      }
    }finally{
      if(opened()&&p===current){
        renderSamples();renderPool();report();lock(false,errors.length?'Пропущено '+errors.length+' · '+errors[0]:'');
      }
    }
  }
  async function saveProfile(){
    const p=current;
    lock(true,'Проверяю образцы и пересчитываю профиль…');
    try{
      const data=await request('save',{id:p.id,name:p.name,state:p.state,emotion:p.emotion,
        sources:p.samples.map(s=>s.source),pinned:manual?p.samples.findIndex(s=>s.hash===manual):null});
      const selected=$('reference').value;
      const next=p.id&&selected==='profile:'+p.id?'profile:'+data.id:selected;
      await refreshVoices(next);
      if(opened()&&p===current){waiting=false;selectedProfile(data.id);notice('Профиль сохранён · '+data.name)}
    }finally{if(opened()&&p===current)lock(false)}
  }
  function apply(series){
    const val='profile:'+current.id;
    $('reference').value=val;
    if($('reference').value!==val){notice('Обнови список профилей',true);return}
    $('reference').dispatchEvent(new Event('change'));
    if(series)dialog.addEventListener('close',()=>$('batch').click(),{once:true});
    dialog.close();
    if(!series)notice('Выбран профиль · '+title(current));
  }
  async function measure(){
    const p=current;lock(true,'Сравниваю дубль с профилем…');
    try{
      const m=await request('compare',{id:p.id,source:{id:row.id,take:take.id}});
      if(opened()&&p===current)$('vpResult').textContent='Дубль · '+percent(m.percent)+
        (m.calibrated==null?'':' · по шкале '+percent(m.calibrated))+
        (m.nearest?' · отрыв от «'+m.nearest+'» '+(m.margin>0?'+':'')+m.margin+' п. п.':'')+
        (m.warning?' · '+m.warning:'');
    }finally{if(opened()&&p===current)lock(false)}
  }
  $('profilesBtn').onclick=async()=>{
    if(!row||!entry)return;
    await save();
    library=await refreshVoices();
    const selected=$('reference').value;
    candidates=[];
    const add=(pool,name,desc,source)=>candidates.push({pool,name,desc,source,key:audioKey(source)});
    const original=(r,pool)=>add(pool,'Оригинал · '+(clean(r.ru)||r.wave),r.wave+' · '+sec(r.samples),{id:r.id});
    if(row.status==='single')original(row,'line');
    entry.takes.forEach((t,i)=>add('line','Дубль '+(i+1)+' · '+t.source,t.draft.text,{id:row.id,take:t.id}));
    page=rows.filter(x=>x.row.status==='single' && x.row.samples>=48000 && x.row.samples<=1440000);
    for(const x of page)original(x.row,'page');
    const copies=await request('page',{ids:page.filter(x=>x.takes).map(x=>x.row.id)});
    for(const x of copies)add('page',x.name,x.text,{id:x.id,take:x.take});
    for(const v of library)add('voices',v.name,v.wave,{voice:v.id});
    activeTab='line';waiting=false;
    selectedProfile(selected.startsWith('profile:')?selected.slice(8):profiles[0]?.id);
  };
})();

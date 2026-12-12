'use strict';
const Cloud=(()=>{
  const eleven='ElevenLabs',router='OpenRouter',fish='Fish Audio',ya='Yandex SpeechKit';
  const model=(id,voices=[],format='mp3')=>({id,voices,format});
  const gemini=['Kore','Puck','Zephyr','Charon','Fenrir','Leda','Orus','Aoede'];
  const standard=['george','bella','sarah','adam','alice','brian'];
  const catalog={
    [eleven]:['eleven_v3','eleven_v4','eleven_v4_turbo','eleven_multilingual_v2','eleven_flash_v2_5','eleven_turbo_v2_5'].map(x=>model(x,['JBFqnCBsd6RMkjVDRZzb'])),
    [router]:[
      model('google/gemini-3.1-flash-tts-preview',gemini,'wav'),
      model('google/gemini-2.5-flash-tts',gemini,'wav'),
      model('elevenlabs/eleven-v3',standard),
      model('microsoft/mai-voice-2.1',['Lev','Masha','Grant','Harper'].map(x=>'ru-RU-'+x+':MAI-Voice-2.1')),
      model('x-ai/grok-voice-tts-1.0',['eve','ara','rex','sal','leo'])
    ],
    [fish]:['s3-pro','s2.1-pro','s2-pro','s1'].map(x=>model(x,[],'wav')),
    [ya]:[model('v1',['jane','filipp','ermil','zahar','omazh'])]
  };
  const names=new Map([['JBFqnCBsd6RMkjVDRZzb','George']]);
  let mounted=false;
  const current=()=>$('provider').value;
  const active=engine=>Boolean(current())&&current()===engine;
  const selected=()=>catalog[current()]?.find(x=>x.id===$('cloudModel').value);
  const local=(k)=>{try{return JSON.parse(localStorage.getItem('vs-cloud:'+k))}catch{return null}};
  const remember=(k,value)=>localStorage.setItem('vs-cloud:'+k,JSON.stringify(value));
  const pinKey=()=> $('reference').value.startsWith('profile:')?$('reference').value:'';
  function settings(){
    const provider=current(),opt=selected(),voice=$('cloudVoice').value.trim();
    if(!info.providers?.[provider])throw Error('Добавь ключ в разделе «Ключи»');
    if(!opt||!voice)throw Error('Выбери модель и укажи ID голоса');
    return {model:opt.id,voice,format:opt.format};
  }
  function approve(provider,config,texts){
    const count=texts.reduce((sum,t)=>sum+[...t].length,0);
    if(!texts.length||texts.some(t=>!t.trim()||[...t].length>5000))throw Error('Каждая фраза должна содержать от 1 до 5000 символов');
    return confirm(provider+' · '+config.model+'\nГолос '+config.voice+'\n\nЗапросов — '+texts.length+', символов — '+num(count)+'. Возможна оплата по тарифу провайдера.\n\n'+(texts.length===1?texts[0].slice(0,320)+'\n\n':'')+'Отправить текст для синтеза? Исходное аудио и локальный профиль останутся на этом компьютере.');
  }
  function voices(preferred){
    const opt=selected(),p=current();
    if(!opt)return;
    $('cloudVoices').replaceChildren(...opt.voices.map(id=>new Option(names.get(id)||id,id)));
    const input=$('cloudVoice');
    input.value=preferred??local(p+'/'+opt.id)??opt.voices.find(x=>x.startsWith('ru-RU-'))??opt.voices[0]??'';
    input.placeholder=p===fish?'reference_id из Fish Audio':'Имя или ID голоса';
    remember(p,opt.id);modelStatus();
  }
  function render(preferred,voice){
    const p=current();
    if(!p){modelStatus();return}
    const options=catalog[p];
    $('cloudModel').replaceChildren(...options.map(x=>new Option(x.id,x.id)));
    const id=preferred||local(p);
    if(options.some(x=>x.id===id))$('cloudModel').value=id;
    $('cloudRefresh').hidden=p!==router&&p!==eleven;
    $('audition').hidden=p!==eleven;
    $('cloudRefresh').textContent=p===router?'Каталог моделей':'Мои голоса';
    voices(voice);
  }
  function pinStatus(){
    const key=pinKey(),saved=key&&local(key);
    $('cloudPin').disabled=!key||!selected()||!info.providers?.[current()]||!$('cloudVoice').value.trim();
    $('cloudPin').title=key?'Сохранить выбор для профиля в этом браузере':'Выбери профиль в «Образец голоса»';
    $('cloudNote').textContent=saved?'Для профиля · '+saved.provider+' · '+saved.model+' · '+saved.voice:key?'Закрепить провайдера и голос за выбранным профилем в этом браузере.':'Для привязки голоса выбери профиль ниже. Аудио остаётся локальным.';
    $('usePin').hidden=!saved;
    $('dropPin').hidden=!saved;
  }
  function update(data,line){
    $('leadReview').hidden=!data.leads;
    $('leadReview').onclick=()=>window.open('/leads','_blank','noopener');
    if(!data.providers)return false;
    if(!mounted){
      mounted=true;
      $('providers').hidden=false;
      for(const p of Object.keys(catalog))$('provider').add(new Option(p,p));
      $('provider').onchange=()=>render();
      $('cloudModel').onchange=()=>voices();
      $('cloudVoice').oninput=()=>{remember(current()+'/'+selected().id,$('cloudVoice').value.trim());modelStatus()};
      $('manageKeys').onclick=keys;
      $('audition').onclick=()=>openActors();
      $('reference').addEventListener('change',pinStatus);
      $('cloudPin').onclick=()=>{
        const key=pinKey();if(!key)return;
        remember(key,{provider:current(),...settings()});pinStatus();notice('Голос закреплён за профилем в этом браузере');
      };
      $('usePin').onclick=()=>{
        const saved=local(pinKey());if(!saved||!Object.hasOwn(catalog,saved.provider))return;
        if(!catalog[saved.provider].some(m=>m.id===saved.model)){
          notice('Обнови каталог у '+saved.provider+' и проверь доступность модели',true);return;
        }
        $('provider').value=saved.provider;render(saved.model,saved.voice);
      };
      $('dropPin').onclick=()=>{localStorage.removeItem('vs-cloud:'+pinKey());pinStatus()};
      $('cloudRefresh').onclick=refresh;
    }
    const p=current();
    $('cloudFields').hidden=!p;
    $('localEngine').hidden=!!p;
    pinStatus();
    if(!p)return false;
    $('style').parentElement.hidden=true;
    $('chips').hidden=true;
    $('reference').options[0].textContent='Без оценки по профилю';
    const connected=!!data.providers[p];
    const valid=connected&&selected()&&$('cloudVoice').value.trim();
    $('generate').disabled=!valid||line?.status!=='single';
    $('status').textContent=connected?'Ключ задан':'Нужен ключ';
    $('status').classList.toggle('warn',!connected);
    $('warning').textContent=connected?'За запросы может взиматься плата. Профиль ниже используется только для оценки.':'Открой «Ключи», чтобы подключить '+p+'.';
    return true;
  }
  async function refresh(){
    const provider=current();
    $('cloudRefresh').disabled=true;
    try{
      const data=await api('provider',{provider,action:provider===router?'catalog':'voices'});
      if(provider===router){
        catalog[router]=data;
        notice('Моделей с готовыми голосами · '+data.length);
      }else{
        if(!data.voices.length)throw Error('Нет голосов. Можно указать ID вручную.');
        for(const v of data.voices)names.set(v.id,v.name);
        catalog[eleven].forEach(m=>m.voices=data.voices.map(v=>v.id));
        notice('Голоса ElevenLabs · '+data.voices.length+(data.more?' · остальные доступны по ID':''));
      }
      if(current()===provider)render($('cloudModel').value,selected()?$('cloudVoice').value:undefined);
    }finally{$('cloudRefresh').disabled=false}
  }
  function keys(){
    modal('providers','Ключи провайдеров',
      '<p class="note">Ключи сохраняются в диспетчере учётных данных Windows для текущего пользователя. Расходовать их может только владелец студии с этого компьютера.</p>'+
      '<div class="keyList">'+Object.entries(info.providers).map(([p,ready])=>
        '<div class="keyRow"><div class="heading"><b>'+esc(p)+'</b><small class="'+(ready?'good':'muted')+'">'+(ready?'Ключ задан':'Нет ключа')+'</small></div>'+
        '<div class="cloudRow"><input type="password" aria-label="Ключ '+esc(p)+'" autocomplete="new-password" spellcheck="false" maxlength="2048" placeholder="'+(ready?'Новый ключ для замены':p===ya?'API-ключ сервисного аккаунта':'API-ключ')+'">'+
        '<button data-save="'+esc(p)+'">Сохранить</button>'+(ready?'<button data-remove="'+esc(p)+'">Удалить</button>':'')+'</div></div>').join('')+'</div>'+
      '<p class="note">Сохранение не отправляет запрос провайдеру. Доступ и тариф проверяются у сервиса при использовании. Игровые записи не загружаются.</p>');
    for(const button of $('modalBody').querySelectorAll('[data-save],[data-remove]'))button.onclick=async()=>{
      const provider=button.dataset.save||button.dataset.remove,action=button.dataset.save?'save':'remove';
      const input=button.parentElement.querySelector('input');
      if(action==='remove'&&!confirm('Удалить сохранённый ключ '+provider+' с этого компьютера?'))return;
      const key=input.value.trim();input.value='';button.disabled=true;
      try{
        info.providers=await api('provider',{action,provider,key});
        modelStatus();
        if(button.isConnected&&$('modal').open&&modalMode==='providers')keys();
        notice(action==='save'?'Ключ сохранён':'Ключ удалён');
      }finally{button.disabled=false}
    };
    $('modal').addEventListener('close',()=>document.querySelectorAll('.keyList input').forEach(el=>el.value=''),{once:true});
  }
  function useActor(id,name,modelId){
    names.set(id,name);
    for(const m of catalog[eleven])if(!m.voices.includes(id))m.voices.push(id);
    $('provider').value=eleven;
    remember(eleven+'/'+modelId,id);
    render(modelId,id);
  }
  return {current,active,settings,approve,update,useActor};
})();

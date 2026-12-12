'use strict';

// References and scores stay on this server. Only user-entered material goes to creation endpoints.
function openActors(){
  if(!info.providers?.ElevenLabs)return notice('Добавь ключ ElevenLabs через «Ключи»',true);
  const model=$('cloudModel').value,ref=$('reference'),profile=ref.value.startsWith('profile:');
  const target=profile?ref.selectedOptions[0].textContent:row?.label;
  const source={reference:profile?ref.value:'original',id:row?.id};
  const dialog=$('modal');
  modal('actors','Кастинг · ElevenLabs',`
    <div id="auditionPanel">
      <div class="audHead"><span class="note">${esc(model)}</span><button id="audQuota">Проверить лимиты</button></div>
      <p class="note" id="audBalance"></p>
      <div class="audNav">
        <button data-tab="library">Мои голоса</button>
        <button data-tab="design">Voice Design</button>
        <button data-tab="record">Запись диктора</button>
      </div>
      <div id="audLibrary">
        <div class="cloudRow"><input id="audFilter" type="search" aria-label="Поиск по голосам" placeholder="Имя или ID"><button id="audReload">Обновить</button></div>
        <p class="note">Здесь звучат готовые демозаписи. Синтез не запускается.</p>
      </div>
      <div id="audNew" hidden>
        <label>Имя голоса в ElevenLabs<input id="audName" maxlength="64" placeholder="Например, роль 01"></label>
        <div id="audDesign">
          <div class="cloudRow"><span>Описание для роли</span><button id="audFirst">Люсия</button><button id="audSecond">Джейсон</button></div>
          <label>Как звучит новый голос<textarea id="audPrompt" maxlength="1000" placeholder="Опиши тембр, возраст, интонацию и акцент. От 20 символов."></textarea></label>
          <label>Текст для пробы на русском<textarea id="audScript" maxlength="1000">Слушай, у меня есть идея. Давай сегодня уедем к морю, отключим телефоны и хотя бы на один вечер забудем обо всём. Ну что, рискнём?</textarea></label>
          <p class="note">В ElevenLabs уйдут описание и текст пробы. Имя понадобится при сохранении одного из вариантов.</p>
          <button id="audGenerate">Создать пробы за кредиты</button>
        </div>
        <div id="audRecord">
          <p>Instant Voice Cloning</p>
          <p class="note">Выбери чистую запись одного диктора без музыки. Лучше 1–2 минуты. WAV PCM16, 16–48 кГц, один или два канала, 10–180 секунд, до 36 МиБ.</p>
          <input type="file" id="audFile" accept=".wav,audio/wav" aria-label="Запись диктора">
          <audio id="audCheck" controls hidden></audio>
          <label><input id="audConsent" type="checkbox"> У меня есть права на запись и согласие диктора на передачу в ElevenLabs и клонирование голоса.</label>
          <button id="audClone" disabled>Создать голос из записи</button>
        </div>
      </div>
      <div id="audCompare">
        <p class="note">Сравнение на этом компьютере · ${esc(target||'выбери реплику или профиль')}<br>Баллы по тембру помогают отобрать кандидатов. Сходство на слух проверь по нескольким фразам.</p>
        <div class="cloudRow"><button id="audRank">Сравнить демо</button><button id="audStop" hidden>Остановить</button></div>
      </div>
      ${profile?'<label><input type="checkbox" id="audPin"> Закрепить выбранный голос и модель за профилем в этом браузере</label>':''}
      <p id="audResult" role="status"></p>
      <div id="audList"></div>
    </div>`);
  const root=$('auditionPanel'),result=$('audResult'),cards=$('audList');
  const tabs=[...root.querySelectorAll('[data-tab]')];
  let tab='',library=[],designs=[],loaded=false,more=false,epoch=0,locked=false,recordURL;
  const alive=()=>dialog.open&&root.isConnected&&modalMode==='actors';
  const status=(s,error=false)=>{result.textContent=s;result.classList.toggle('warn',error)};
  const fail=e=>status(e.message||String(e),true);
  const call=(action,args,file)=>api('actors',{action,...args},file);
  const release=items=>items.forEach(item=>{if(item.url)URL.revokeObjectURL(item.url)});
  function stopRanking(){
    epoch++;
    $('audStop').hidden=true;
    $('audRank').disabled=!target;
  }
  const blockCancel=e=>{if(locked)e.preventDefault()};
  dialog.addEventListener('cancel',blockCancel);
  dialog.addEventListener('close',()=>{
    epoch++;
    dialog.removeEventListener('cancel',blockCancel);
    root.querySelectorAll('audio').forEach(el=>el.pause());
    release([...library,...designs,{url:recordURL}]);
    root.remove();
  },{once:true});
  async function create(run){
    if(locked)return;
    stopRanking();
    locked=true;
    root.inert=true;
    $('close').disabled=true;
    status('Ждём ответ ElevenLabs…');
    try{await run()}catch(e){fail(e)}
    finally{root.inert=false;$('close').disabled=false;locked=false}
  }
  function choose(id,name){
    Cloud.useActor(id,name,model);
    const pin=profile&&$('audPin').checked;
    if(pin)$('cloudPin').click();
    dialog.close();
    notice(name+(pin?' · голос закреплён за профилем':' · выбран для синтеза'));
  }
  function created(response,name){
    if(response.verification){
      loaded=false;
      return status('Голос создан. Подтверди его в ElevenLabs, затем обнови «Мои голоса». ID '+response.id);
    }
    choose(response.id,name);
  }
  function voiceName(){
    const name=$('audName').value.trim();
    if(!name)status('Введи имя голоса для сохранения',true);
    return name;
  }
  function save(item){
    const name=voiceName();
    if(name&&confirm('Сохранить пробу «'+item.name+'» как «'+name+'»? Голос займёт место в ElevenLabs.')){
      create(async()=>created(await call('create',{generated:item.id,description:item.description,name,confirmed:true}),name));
    }
  }
  function visible(){
    if(tab==='design')return designs;
    if(tab!=='library')return [];
    const filter=$('audFilter').value.trim().toLowerCase();
    return library.filter(v=>(v.name+' '+v.id).toLowerCase().includes(filter));
  }
  async function sample(item){
    if(!item.blob){
      item.pending??=api('elevenPreview',{voice:item.id}).finally(()=>{item.pending=null});
      item.blob=await item.pending;
    }
    return item.blob;
  }
  function render(){
    cards.querySelectorAll('audio').forEach(a=>a.pause());
    cards.replaceChildren();
    const items=visible().sort((a,b)=>(b.score?.percent??-1)-(a.score?.percent??-1));
    $('audRank').disabled=!target||!items.some(v=>v.demo);
    for(const v of items){
      const card=document.createElement('div');
      card.className='audVoice';
      card.innerHTML=`<div class="cloudRow"><b>${esc(v.name)}</b><small></small>
        <button class="listen" ${v.demo?'':'disabled'}>${v.demo?'Слушать':'Без демо'}</button>
        <button class="pick">${v.description?'Сохранить и выбрать':'Выбрать'}</button></div>`;
      const rating=card.querySelector('small');
      if(v.score){
        rating.textContent=v.score.percent.toFixed(1)+' / 100';
        if(v.score.warning){
          const note=document.createElement('div');
          note.className='note';note.textContent=v.score.warning;card.append(note);
        }
      }
      card.querySelector('.pick').onclick=()=>v.description?save(v):choose(v.id,v.name);
      const button=card.querySelector('.listen');
      button.onclick=async()=>{
        button.disabled=true;
        try{
          const blob=await sample(v);
          if(!alive()||!card.isConnected)return;
          v.url??=URL.createObjectURL(blob);
          const player=new Audio(v.url);
          player.controls=true;
          player.onplay=()=>cards.querySelectorAll('audio').forEach(a=>{if(a!==player)a.pause()});
          card.append(player);button.hidden=true;
          await player.play();
        }catch(e){if(card.isConnected)fail(e)}
        finally{button.disabled=false}
      };
      cards.append(card);
    }
  }
async function load(){
    stopRanking();
    const version=epoch;
    status('Загружаем голоса…');
    try{
      const data=await call('list');
      if(!alive()||version!==epoch)return;
      release(library);
      library=data.voices;
      loaded=true;more=data.more;
      status(more?'Показаны первые 100 голосов':'Голосов в библиотеке — '+library.length);
      render();
    }catch(e){if(version===epoch)fail(e)}
  }
  function show(next){
    stopRanking();
    tab=next;
    root.querySelectorAll('audio').forEach(el=>el.pause());
    for(const button of tabs)button.setAttribute('aria-pressed',String(button.dataset.tab===tab));
    $('audLibrary').hidden=tab!=='library';
    $('audNew').hidden=tab==='library';
    $('audDesign').hidden=tab!=='design';
    $('audRecord').hidden=tab!=='record';
    $('audCompare').hidden=tab==='record';
    status(tab==='library'&&more?'Показаны первые 100 голосов':'');
    render();
    if(tab==='library'&&!loaded)load();
  }
  for(const button of tabs)button.onclick=()=>show(button.dataset.tab);
  $('audReload').onclick=load;
  $('audFilter').oninput=()=>{if(loaded){stopRanking();status('');render()}};
  $('audStop').onclick=()=>{stopRanking();status('Сравнение остановлено');render()};
  $('audRank').onclick=async()=>{
    const version=++epoch;
    const items=visible().filter(v=>v.demo);
    $('audRank').disabled=true;
    $('audStop').hidden=false;
    let failed=0,lastError='';
    for(const [i,v] of items.entries()){
      if(version!==epoch||!alive())return;
      status('Сравниваем '+(i+1)+' из '+items.length+' · '+v.name);
      try{
        const blob=await sample(v);
        if(version!==epoch||!alive())return;
        v.score??=await call('score',source,blob);
      }catch(e){failed++;lastError=e.message}
    }
    if(version!==epoch||!alive())return;
    stopRanking();
    status('Оценено '+(items.length-failed)+' из '+items.length+(failed?'. '+lastError:'. Сначала самые близкие по тембру.'),failed>0);
    render();
  };
  $('audQuota').onclick=async e=>{
    const button=e.currentTarget,output=$('audBalance');
    button.disabled=true;
    try{
      const q=await call('quota');
      output.textContent=[q.tier,q.limit!=null&&q.used!=null?'Осталось кредитов · '+num(q.limit-q.used):'',
        q.slots!=null?'Лимит голосов · '+q.slots:'',q.instant==null?'':q.instant?'IVC доступен':'IVC недоступен'].filter(Boolean).join(' · ');
    }catch(e){output.textContent=e.message+' Для лимитов проверь право User → Read.'}
    finally{button.disabled=false}
  };
  $('audFirst').onclick=()=>{$('audPrompt').value='Native Russian, female, late twenties. Warm lower register, slightly husky edges, clear diction. Intimate, streetwise and quick-witted. Natural conversational rhythm, subtle shifts from teasing to serious. Clean studio recording.'};
  $('audSecond').onclick=()=>{$('audPrompt').value='Native Russian, male, early thirties. Low warm baritone with a little grain. Calm, understated, dry humor, relaxed pauses. Close conversational delivery, no announcer projection. Clean studio recording.'};
  $('audGenerate').onclick=()=>{
    const description=$('audPrompt').value.trim(),text=$('audScript').value.trim();
    if([...description].length<20||[...text].length<100)return status('Нужно хотя бы 20 символов описания и 100 символов текста',true);
    if(!confirm('Передать в ElevenLabs описание и текст ('+[...text].length+' символов) для платной пробы?\n\n'+description+'\n\n'+text+(designs.length?'\n\nПредыдущие пробы в окне будут заменены.':'')))return;
    create(async()=>{
      const data=await call('design',{description,text,confirmed:true});
      const next=data.previews.map((v,i)=>({
        id:v.id,name:'Проба '+(i+1),description,demo:true,
        blob:new Blob([Uint8Array.from(atob(v.audio),c=>c.charCodeAt(0))],{type:'audio/mpeg'})
      }));
      release(designs);designs=next;
      status('Пробы готовы. Сохрани понравившийся вариант перед закрытием окна.');
      render();
    });
  };
  const upload=$('audFile'),player=$('audCheck'),consent=$('audConsent'),clone=$('audClone');
  consent.onchange=()=>{clone.disabled=!consent.checked||!upload.files.length};
  upload.onchange=()=>{
    consent.checked=false;
    player.pause();
    if(recordURL)URL.revokeObjectURL(recordURL);
    player.removeAttribute('src');player.hidden=true;
    const file=upload.files[0];
    if(file?.size>36*1024*1024){upload.value='';status('Файл больше 36 МиБ',true)}
    else if(file){
      recordURL=URL.createObjectURL(file);player.src=recordURL;player.hidden=false;
      status('Прослушай запись перед отправкой');
    }
    consent.onchange();
  };
  clone.onclick=()=>{
    const name=voiceName(),file=upload.files[0];
    if(!name||!file||!consent.checked)return;
    if(!confirm('Передать в ElevenLabs запись «'+file.name+'» и имя «'+name+'»? Клон займёт место в аккаунте. Возможна дополнительная проверка диктора.'))return;
    create(async()=>{
      const response=await call('clone',{name,consent:true,confirmed:true},file);
      consent.checked=false;consent.onchange();
      created(response,name);
    });
  };
  show('library');
}

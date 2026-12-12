'use strict';
(() => {
  const hz=48000, dialog=$('modal'), startIcon=svg('play'), stopIcon=svg('pause');
  const clamp=(n,a,b)=>Math.max(a,Math.min(n,b)), ms=n=>Math.round(n/48*100)/100;
  const n=id=>Number($(id).value), val=(id,value)=>$(id).value=value;
  const labels={move:'Сдвиг',adjust:'Звук',replace:'Замена',mute:'Тишина'};
  const markup=`
  <div class="mixLayout">
    <section class="mixMain">
      <div class="mixTransport">
        <button id="mxPlay" class="primary" title="Пробел · выделение"></button>
        <button id="mxNear" title="С паузами по обе стороны">В контексте</button>
        <button id="mxWhole">Целиком</button>
        <button class="icon" id="mxLoop" title="Повтор"></button>
        <select id="mxRate" aria-label="Скорость прослушивания"><option value="1">1×</option><option value=".75">0,75×</option><option value=".5">0,5×</option></select>
        <div class="spacer"></div>
        <button id="mxBefore" title="A · исходный дубль">До</button><button id="mxAfter" class="active" title="B · текущий монтаж">После</button>
      </div>
      <div class="mixTop">
        <b id="mxTitle" class="mixTitle warn"></b>
        <span class="mono" id="mxSpan"></span>
        <div class="mixFlex"><button id="mxAll">Всё</button><button id="mxMinus" title="Отдалить">−</button><button id="mxZoom" title="Увеличить выделение">К выделению</button><button id="mxPlus" title="Приблизить">+</button></div>
      </div>
      <div class="mixWave"><canvas id="mxCanvas" aria-label="Выделение на дорожке дубля"></canvas></div>
      <input id="mxZoomBar" type="range" min="0" max="1000" value="0" hidden aria-label="Прокрутка дорожки">
      <div id="mxWords" class="mixWords"></div>
      <div id="mxIssues" class="mixWords" hidden></div>
      <div class="mixPad">
        <label>От<input class="markIn" type="number" step="1" id="mxIn" aria-label="Начало выделения, мс"></label>
        <label>до<input class="markOut" type="number" step="1" id="mxOut" aria-label="Конец выделения, мс"> мс</label>
        <button id="mxSnap" title="Уточнить края в тихих местах">К паузам</button>
        <label class="check"><input type="checkbox" id="mxStick" checked>Привязка</label>
      </div>
      <div class="mixCaption">Потяни по волне, чтобы выделить звук. За края рамки можно тянуть. Щелчок по слову выделяет его, Shift расширяет выделение.</div>
      <section id="mxShelf" class="mixDivider" hidden>
        <div class="mixStrip"><b class="good">Вставка</b><span id="mxDuration" class="mono"></span></div>
        <div class="mixSources"><select id="mxSource" aria-label="Источник вставки"></select><button id="mxSolo">Послушать вставку</button></div>
        <div id="mxDonorView">
          <div class="mixWave"><canvas id="mxDonorCanvas" aria-label="Границы вставки"></canvas></div>
          <div id="mxSourceWords" class="mixWords mint"></div>
          <div class="mixPad mint">
            <label>От<input class="markIn" type="number" step="1" id="mxSrcIn" aria-label="Начало вставки, мс"></label>
            <label>до<input class="markOut" type="number" step="1" id="mxSrcOut" aria-label="Конец вставки, мс"> мс</label>
            <button id="mxEntire">Вся запись</button><button id="mxMirror">Как в дубле</button>
          </div>
        </div>
        <div class="mixCaption" id="mxDonorHint"></div>
      </section>
      <div class="mixDivider">
        <div class="mixTop"><b class="mixTitle" id="mxHistoryTitle">Правки</b>
          <div class="mixFlex"><button id="mxRestore" hidden>Вернуть черновик</button><button id="mxReopen" hidden>Открыть исходный монтаж</button><button id="mxUndo" title="Ctrl+Z">Отменить</button><button id="mxRedo" title="Ctrl+Y">Вернуть</button></div>
        </div>
        <div id="mxHistory" class="mixList"></div>
        <div id="mxReport" class="mixCaption"></div>
      </div>
      <div class="mixDivider"><label>Полный текст после монтажа для сверки GigaAM<textarea rows="1" maxlength="1500" id="mxText"></textarea></label>
      <div class="mixStrip"><button id="mxUseWords" title="Подставить слова по текущей разметке">Взять слова с дорожки</button><span class="mixCaption" id="mxSaved"></span></div></div>
    </section>
    <aside class="mixSide">
      <div class="mixTabs"><button data-mode="adjust" class="active">Звук</button><button data-mode="move">Сдвиг</button><button data-mode="mute">Тишина</button><button data-mode="replace">Замена</button></div>
      <div id="mxGen" hidden>
        <div class="mixFlex"><button id="mxOther">Из дубля</button><button id="mxSynth">Перезапись</button><button id="mxFile" title="Вставка из файла WAV">WAV</button><input id="mxFileInput" type="file" accept=".wav,audio/wav" hidden></div>
        <div id="mxControls">
          <label>Только новые слова<textarea rows="2" id="mxPrompt" placeholder="Например, я поняла" maxlength="500"></textarea></label>
          <label class="check" title="Генерация с соседними словами для естественной интонации. При точном распознавании выбирается нужная середина."><input type="checkbox" id="mxContext">Произнести с соседними словами</label>
          <div class="pair"><select id="mxEngine" aria-label="Модель фрагмента"><option>ZONOS3-Mini</option><option>VoxCPM2</option><option>Qwen3-TTS</option></select><select id="mxCount" aria-label="Число вариантов"><option value="1">1 вариант</option><option value="2">2 варианта</option><option value="3">3 варианта</option></select></div>
          <div class="pair"><select id="mxVoice" aria-label="Образец для вставки"></select></div>
          <div class="pair"><input id="mxStyle" maxlength="500" placeholder="Подача, эмоция" aria-label="Подача фрагмента"></div>
          <button id="mxGenerate" class="wide">Сгенерировать фрагмент</button>
          <div class="mixCaption" id="mxProgress"></div>
        </div>
      </div>
      <div id="mxTransform">
        <div id="mxReplaceOptions" hidden>
          <label class="check"><input id="mxFit" type="checkbox" checked>Вместить в выделение</label>
          <label class="check"><input id="mxTrim" type="checkbox">Убрать тишину по краям</label>
          <label class="check"><input id="mxLevel" type="checkbox" checked>Подобрать громкость</label>
          <label class="check" title="Сравнить основной тон с заменяемым фрагментом. Поправка до двух полутонов."><input id="mxAutoPitch" type="checkbox">Сблизить высоту голоса</label>
        </div>
        <div id="mxKnobs">
          <div class="pair"><label>Громкость, дБ<input id="mxGain" min="-24" max="24" type="number" step=".5" value="0"></label><label>Тон, полутоны<input id="mxPitch" min="-12" max="12" type="number" step=".25" value="0"></label></div>
        </div>
        <div class="pair"><label id="mxTempoLabel">Темп, ×<input id="mxTempo" type="number" min=".5" max="2" step=".05" value="1"></label><label>Сдвиг, мс<input id="mxShift" type="number" step="1" value="0"></label></div>
        <div class="mixFlex" id="mxNudge"><button data-nudge="-50">−50</button><button data-nudge="-10">−10</button><button data-nudge="10">+10</button><button data-nudge="50">+50</button></div>
      </div>
      <div class="pair"><label>Шов, мс<input id="mxFade" min="0" max="100" type="number" step="1" value="8"></label><button id="mxDefaults">Сбросить</button></div>
      <div class="mixCaption" id="mxExplain"></div>
      <button class="wide" id="mxTry">Прослушать правку</button>
      <button class="wide primary" id="mxApply">Применить к дорожке</button>
      <div id="mxFeedback" class="mixCaption" role="status"></div>
      <div class="mixDivider">
        <button class="wide" id="mxPublish">Сохранить новым дублем</button>
        <div class="mixCaption">Сохранятся применённые правки. Исходники останутся без изменений.</div>
      </div>
    </aside>
  </div>`;
  let session, playerNode, clockFrame;
  const live=s=>session===s&&dialog.open&&modalMode==='edit';
  const fallback=()=>({l:0,r:0,len:0,buffer:null,words:[],from:0,to:0,anchor:null});
  const pane=t=>t===session.main?'':'Src';
  const canvas=t=>$(t===session.main?'mxCanvas':'mxDonorCanvas');
  const message=(txt,error=false)=>{
    if(!$('mxFeedback'))return;
    $('mxFeedback').textContent=txt;
    $('mxFeedback').classList.toggle('mixError',error);
  };
  function halt(){
    cancelAnimationFrame(clockFrame);
    if(playerNode){playerNode.onended=null;playerNode.stop();playerNode.disconnect();playerNode=null}
    if(session&&live(session)){
      $('mxPlay').innerHTML=startIcon+' Выделение';
      draw(session.main);draw(session.src);
    }
  }
  async function decode(data){
    context??=new AudioContext({sampleRate:hz});
    const wav=await context.decodeAudioData(data);
    if(wav.sampleRate!==hz)throw Error('Для монтажа требуется дорожка 48 кГц');
    return wav;
  }
  async function load(id,key){
    const part=key.startsWith('part:')?key.slice(5):undefined;
    const blob=await api('audio',{id,take:part?'':key.replace(/^take:/,''),part});
    return decode(await blob.arrayBuffer());
  }
  function fill(t,buffer,transcript){
    Object.assign(t,fallback(),{buffer,len:buffer.length,to:buffer.length,r:buffer.length,
      words:(transcript?.words||[]).map(w=>({text:w.text,l:clamp(Math.round(w.start*hz),0,buffer.length),r:clamp(Math.round(w.end*hz),0,buffer.length)})).filter(w=>w.r>w.l)});
  }
  function draw(t,at=-1){
    if(!t.buffer||!session||!live(session))return;
    const c=canvas(t),w=c.clientWidth,h=c.clientHeight;
    if(!w||!h)return;
    const dpr=window.devicePixelRatio||1;
    if(c.width!==Math.round(w*dpr)||c.height!==Math.round(h*dpr)){c.width=w*dpr;c.height=h*dpr}
    const ctx=c.getContext('2d');ctx.setTransform(dpr,0,0,dpr,0,0);
    ctx.clearRect(0,0,w,h);
    const main=t===session.main;
    const data=(main&&session.before?session.base:t.buffer).getChannelData(0);
    const color=main?'#ffbf56':'#70ddc2',range=t.to-t.from;
    const x=i=>(i-t.from)/range*w,mid=h/2+8;
    const step=[.001,.002,.005,.01,.02,.05,.1,.2,.5,1,2,5,10,20,60,120].find(i=>i*hz*w/range>=66)||120;
    ctx.font='10px Consolas, monospace';
    for(let i=Math.ceil(t.from/hz/step)*step;i<=t.to/hz;i+=step){
      const a=x(i*hz);
      ctx.fillStyle='#24262d';ctx.fillRect(a,19,1,h);
      ctx.fillStyle='#878b99';ctx.fillText(i.toFixed(step<.01?3:2)+' с',a+3,13);
    }
    const l=x(t.l),r=x(t.r);
    ctx.fillStyle=color+'1f';ctx.fillRect(l,18,r-l,h-18);
    ctx.fillStyle=color+'62';ctx.fillRect(0,mid,w,1);
    ctx.fillStyle=color;
    for(let i=0;i<w;i++){
      const lo=t.from+Math.floor(i*range/w),hi=Math.min(t.to,t.from+Math.ceil((i+1)*range/w));
      let low=0,high=0;
      const stride=Math.max(1,Math.floor((hi-lo)/280));
      for(let j=lo;j<hi;j+=stride){low=Math.min(low,data[j]);high=Math.max(high,data[j])}
      ctx.fillRect(i,mid-high*(h-23)*.5,1,Math.max(.5,(high-low)*(h-23)*.5));
    }
    for(const a of [l,r]){ctx.fillRect(a-1,18,2,h);ctx.fillRect(a-4,17,8,11)}
    if(main){
      if(!session.before)for(const report of session.reports){
        ctx.fillStyle='#a18cff';ctx.fillRect(x(report.dst_start),h-4,x(report.dst_end)-x(report.dst_start),3)
      }
      const shift=Math.round(n('mxShift')*48);
      if(shift&&['move','adjust'].includes(session.mode)){
        ctx.strokeStyle='#e6e3fc';ctx.setLineDash([4,3]);ctx.strokeRect(x(t.l+shift),31,(r-l)/n('mxTempo'),h-38);ctx.setLineDash([]);
      }
    }
    if(at>=0){ctx.fillStyle='white';ctx.fillRect(x(at),0,1.5,h)}
  }
function setBefore(before){
    session.before=before;
    $('mxBefore').classList.toggle('active',before);
    $('mxAfter').classList.toggle('active',!before);
    draw(session.main);
  }
  async function listen(t,what='region',custom=null){
    if(!t.buffer)return;
    const s=session;
    halt();
    await context.resume();
    if(!live(s))return;
    if(custom)setBefore(false);
    const main=t===s.main;
    const sound=custom||(main&&s.before?s.base:t.buffer);
    const pad=what==='around'?Math.floor(.42*hz):0;
    const a=what==='all'?0:Math.max(t.l-pad,0),b=what==='all'?sound.length:Math.min(t.r+pad,sound.length);
    if(b<=a)return;
    const node=playerNode=context.createBufferSource();
    node.buffer=sound;node.connect(context.destination);
    const rate=+valOf('mxRate');node.playbackRate.value=rate;
    node.loop=s.loop;node.loopStart=a/hz;node.loopEnd=b/hz;
    const begin=context.currentTime;
    node.onended=()=>{if(playerNode===node)halt()};
    if(node.loop)node.start(0,a/hz);else node.start(0,a/hz,(b-a)/hz);
    $('mxPlay').innerHTML=stopIcon+' Стоп';
    function tickMix(){
      if(!live(s)||playerNode!==node)return;
      const pos=a+((context.currentTime-begin)*rate*hz)%(b-a);
      draw(t,pos);
      clockFrame=requestAnimationFrame(tickMix);
    }
    tickMix();
  }
  const valOf=id=>$(id).value;
  const getWords=t=>t.words.filter(w=>(w.l+w.r)/2>=t.l&&(w.l+w.r)/2<t.r);
  function showIssues(){
    const s=session, box=$('mxIssues'), nodes=$('mxWords').children;
    const corrections=voiceCorrections(s.main.words,valOf('mxText'));
    box.hidden=!corrections.length;
    box.textContent='Сверь на слух';
    for(const node of nodes)node.classList.remove('mismatch');
    for(const c of corrections){
      for(let i=c.start;i<c.end;i++)nodes[i].classList.add('mismatch');
      const b=document.createElement('button');
      b.textContent=c.before+' → '+(c.after||'тишина');
      b.title=c.missing?'Пропущенные слова выделены вместе с соседним словом':'Выделить и подготовить исправление';
      b.onclick=()=>{
        if(s.busy)return;
        nodes[c.start].click();
        if(c.end>c.start+1)nodes[c.end-1].dispatchEvent(new MouseEvent('click',{bubbles:true,shiftKey:true}));
        mode(c.after?'replace':'mute');
        if(c.after){
          showSynth(true);
          val('mxPrompt',c.after);
          $('mxContext').checked=false;
        }
        message((c.missing?'Пропуск захвачен с соседним словом. ':'')+'Проверь границы на слух. '+(c.after?'Сгенерируй новую вставку или выбери готовую.':'Проверь, действительно ли это слово лишнее.'));
      };
      box.append(b);
    }
  }
  function refreshWords(t){
    const box=$(t===session.main?'mxWords':'mxSourceWords');
    box.innerHTML=t.words.map((w,i)=>'<button data-ix="'+i+'" title="'+ms(w.l)+' – '+ms(w.r)+' мс">'+esc(w.text)+'</button>').join('');
    if(t===session.main)showIssues();
    box.onclick=e=>{
      if(!e.target.dataset.ix)return;
      halt();
      const ix=+e.target.dataset.ix;
      if(!e.shiftKey||t.anchor==null)t.anchor=ix;
      const i=Math.min(t.anchor,ix),j=Math.max(t.anchor,ix);
      const left=t.words[i],right=t.words[j],prev=t.words[i-1],next=t.words[j+1];
      const a=prev?Math.min(left.l,(left.l+prev.r)>>1):0;
      const b=next?Math.max(right.r,(right.r+next.l)>>1):t.len;
      t.l=quiet(t,Math.max(a,left.l-4800),Math.max(0,prev?.r||0),left.l,3500);
      t.r=quiet(t,Math.min(b,right.r+7200),right.r,Math.min(t.len,next?.l??t.len),4200);
      if(t.r<=t.l){t.l=left.l;t.r=right.r}
      if(t.l<t.from||t.r>t.to)zoom(t,Math.max(t.to-t.from,(t.r-t.l)*1.3));
      selection(t,true);
    };
  }
  function quiet(t,pos,min=0,max=t.len,radius=720){
    // A low-energy window near the proposed cut is preferred, then a zero crossing.
    const data=t.buffer.getChannelData(0);
    pos=clamp(Math.round(pos),0,t.len);
    if(pos===0||pos===t.len||max<=min)return pos;
    let best=pos,score=Infinity;
    for(let i=Math.max(min,pos-radius);i<=Math.min(max,pos+radius);i+=24){
      let power=0;
      for(let j=Math.max(0,i-168);j<Math.min(i+168,t.len);j+=4)power+=data[j]*data[j];
      const cost=power+Math.abs(i-pos)*.000000035;
      if(cost<score){score=cost;best=i}
    }
    const peak=best;
    for(let i=Math.max(0,min,peak-64);i<Math.min(max,t.len,peak+64);i++){
      if(Math.abs(data[i])<Math.abs(data[best]))best=i;
    }
    return best;
  }
  function selection(t,changePrompt=false){
    if(!t.buffer)return;
    const main=t===session.main;
    const key=pane(t);
    val('mx'+key+'In',ms(t.l));val('mx'+key+'Out',ms(t.r));
    const box=$(main?'mxWords':'mxSourceWords');
    const words=getWords(t);
    [...box.children].forEach((el,i)=>el.classList.toggle('active',words.includes(t.words[i])));
    if(main){
      $('mxSpan').textContent=num(ms(t.r-t.l))+' мс';
      if(changePrompt){
        val('mxPrompt',words.map(w=>w.text).join(' '));
        if(words.length&&session.src.words.length&&session.mode==='replace'&&valOf('mxSource').startsWith('take:'))matchWords();
      }
    }
    draw(t);explain();
  }
  function matchWords(){
    const a=session.main,b=session.src;
    if(!b.buffer)return;
    const chosen=getWords(a);
    if(!chosen.length)return;
    const start=b.words.findIndex((w,i)=>chosen.every((v,k)=>b.words[i+k]?.text.toLowerCase()===v.text.toLowerCase())&&
       b.words.slice(0,i).filter(v=>v.text===w.text).length===a.words.slice(0,a.words.indexOf(chosen[0])).filter(v=>v.text===chosen[0].text).length);
    if(start===-1)return;
    const nodes=$('mxSourceWords').children;
    nodes[start]?.click();
    if(chosen.length>1)nodes[start+chosen.length-1]?.dispatchEvent(new MouseEvent('click',{bubbles:true,shiftKey:true}));
  }
  function zoom(t,span,center=(t.l+t.r)/2){
    span=clamp(Math.round(span),Math.min(1920,t.len),t.len);
    t.from=clamp(Math.round(center-span/2),0,t.len-span);
    t.to=t.from+span;
    if(t===session.main){
      $('mxZoomBar').hidden=span===t.len;
      val('mxZoomBar',t.from/Math.max(1,t.len-span)*1000);
    }
    draw(t);
  }
  function bindTrack(t){
    const c=canvas(t),main=t===session.main;
    let drag;
    const where=e=>{
      const r=c.getBoundingClientRect();
      return clamp(Math.round(t.from+(e.clientX-r.left)/r.width*(t.to-t.from)),0,t.len)
    };
    const handle=e=>{
      const p=where(e),tol=(t.to-t.from)*9/c.clientWidth;
      if(Math.abs(p-t.l)<=tol || Math.abs(p-t.r)<=tol)return Math.abs(p-t.l)<Math.abs(p-t.r)?'l':'r';
      if(main&&session.mode==='move'&&p>t.l&&p<t.r)return 'move';
      return 'new';
    };
    c.onpointerdown=e=>{
      if(e.button!==0||!t.buffer||session.busy)return;
      e.preventDefault();halt();
      drag={p:where(e),action:handle(e),moved:false,was:n('mxShift')};
      c.setPointerCapture(e.pointerId);
    };
    c.onpointermove=e=>{
      if(!t.buffer)return;
      if(!drag){c.style.cursor=({l:'ew-resize',r:'ew-resize',move:'grab',new:'crosshair'})[handle(e)];return}
      const p=where(e);
      drag.moved=true;t.anchor=null;
      if(drag.action==='move'){val('mxShift',Math.round(drag.was+(p-drag.p)/48));draw(t);return}
      if(drag.action==='l')t.l=Math.min(p,t.r-1);
      else if(drag.action==='r')t.r=Math.max(p,t.l+1);
      else{t.l=Math.min(drag.p,p,t.len-1);t.r=Math.max(drag.p,p,t.l+1)}
      selection(t);
    };
    c.onpointerup=c.onpointercancel=()=>{
      if(!drag)return;
      if(!drag.moved&&drag.action==='new'){
        const span=t.r-t.l;
        t.l=clamp(drag.p,0,t.len-Math.min(span,4800));
        t.r=Math.min(t.len,t.l+span);
      }
      if(drag.action!=='move'&&$('mxStick').checked){
        if(drag.action!=='r')t.l=quiet(t,t.l,0,t.r-1);
        if(drag.action!=='l')t.r=quiet(t,t.r,t.l+1,t.len);
      }
      selection(t,drag.action!=='move');drag=null;
    };
    if(main)c.onwheel=e=>{
      if(!e.ctrlKey&&!e.shiftKey)return;
      e.preventDefault();
      const width=t.to-t.from;
      if(e.shiftKey)zoom(t,width,t.from+width*(.5+Math.sign(e.deltaY)*.18));
      else zoom(t,width*(e.deltaY>0?1.35:.73),where(e));
    };
    for(const edge of ['In','Out']){
      const box=$('mx'+pane(t)+edge);
      box.onchange=()=>{
        halt();
        const value=Math.round(Number(box.value)*48);
        if(edge==='In')t.l=clamp(value,0,t.r-1);
        else t.r=clamp(value,t.l+1,t.len);
        selection(t,true)
      };
    }
  }
  function explain(){
    const s=session,t=s.main,d=s.src;
    const fit=s.mode==='replace'&&$('mxFit').checked;
    $('mxTempo').disabled=$('mxShift').disabled=fit;
    $('mxNudge').hidden=fit;
    $('mxDuration').textContent=d.buffer?num(ms(d.r-d.l))+' мс':'';
    const ratio=(d.r-d.l)/Math.max(1,t.r-t.l);
    $('mxDonorHint').textContent=(s.sourceNote||' ')+(d.buffer&&fit?'Подгонка вставки · '+num(Math.round(ratio*100)/100)+'× до обрезки пауз. Допустимо 0,5–2×.':'Выдели нужный фрагмент на второй волне.');
    $('mxExplain').textContent=({
      adjust:'Обработается только выделенный звук. Остальная реплика сохранится.',
      mute:'Выделение станет паузой. Остальные слова останутся на своих местах.',
      move:'Тяни внутри рамки для сдвига. Пунктир показывает новое положение. Нужно свободное место в паузе.',
      replace:'Вставка заменит только выделенное место. Шов сгладит переходы на краях.'
    })[s.mode];
    draw(t);
  }
  function defaults(){
    for(const [id,value] of Object.entries({mxGain:0,mxPitch:0,mxTempo:1,mxShift:0,mxFade:8}))val(id,value);
    $('mxFit').checked=$('mxLevel').checked=true;$('mxTrim').checked=$('mxAutoPitch').checked=false;
    explain();
  }
  function showSynth(on){
    $('mxOther').classList.toggle('active',!on);
    $('mxSynth').classList.toggle('active',on);
    $('mxControls').hidden=!on;
  }
  function mode(name){
    halt();
    const s=session;s.mode=name;
    for(const b of dialog.querySelectorAll('[data-mode]'))b.classList.toggle('active',b.dataset.mode===name);
    $('mxGen').hidden=$('mxShelf').hidden=$('mxReplaceOptions').hidden=name!=='replace';
    $('mxKnobs').hidden=name==='move';
    $('mxTempoLabel').hidden=name==='move';
    $('mxTransform').hidden=name==='mute';
    if(name==='replace'){
      if(!$('mxSource').options.length)loadParts(s);
      draw(s.src);
    }
    defaults();message('');
  }
  async function loadParts(s,selected){
    const request=s.partRequest=(s.partRequest||0)+1;
    const parts=await api('parts',{id:s.id});
    if(!live(s)||request!==s.partRequest)return;
    s.parts=parts;
    const input=$('mxSource'),keep=selected?'part:'+selected:input.value;
    const group=(title,options)=>{
      const opt=document.createElement('optgroup');opt.label=title;
      options.forEach(([key,label])=>opt.append(new Option(label,key)));
      if(options.length)input.append(opt)
    };
    input.replaceChildren(new Option('Выбери вставку или создай новую',''));
    input.options[0].disabled=true;
    group('Записанные фрагменты',parts.map((p,i)=>['part:'+p.id,'Ф'+(parts.length-i)+' · '+p.request.text+' · '+p.request.engine+' · '+num(Math.round(p.seconds*100)/100)+' с']));
    group('Из готового дубля',entry.takes.map((t,i)=>['take:'+t.id,'Дубль '+(i+1)+' · '+t.source+' · '+(t.similarity?percent(t.similarity):time(t.created))]));
    if([...input.options].some(o=>o.value===keep))input.value=keep;
    if(input.value&&s.loaded!==input.value)await loadSource(s);
    if(!input.value){
      s.loaded=null;$('mxSolo').disabled=true;$('mxDonorView').hidden=true;
    }
  }
  async function loadSource(s){
    const key=valOf('mxSource');
    const serial=++s.loading;
    s.loaded=null;
    $('mxSolo').disabled=true;$('mxDonorView').hidden=true;
    $('mxDonorHint').textContent='Загружаю запись…';
    const buffer=await load(s.id,key);
    if(!live(s)||serial!==s.loading)return;
    const part=s.parts.find(p=>'part:'+p.id===key);
    const transcript=part?.transcript||entry.takes.find(t=>'take:'+t.id===key)?.transcript;
    fill(s.src,buffer,transcript);
    refreshWords(s.src);
    $('mxSolo').disabled=false;$('mxDonorView').hidden=false;
    s.loaded=key;
    s.sourceNote=part?(transcript?.exact?'Слова совпали. ':transcript?'Проверь слова · '+transcript.text+'. ':'Без проверки слов. '):'';
    if(part?.request.context){
      const [a,b]=part.request.context;
      if(transcript?.exact&&b<=s.src.words.length){
        const nodes=$('mxSourceWords').children;
        nodes[a].click();
        if(b>a+1)nodes[b-1].dispatchEvent(new MouseEvent('click',{bubbles:true,shiftKey:true}));
        s.sourceNote+='Выбраны слова внутри фразы. ';
      }else s.sourceNote+='Выдели вставку вручную. ';
    }else if(!part)matchWords();
    selection(s.src);
  }
  function newStep(){
    const s=session, replace=s.mode==='replace';
    if(replace&&!s.loaded)throw Error('Выбери вставку');
    const silent=s.mode==='mute',move=s.mode==='move';
    const fit=replace&&$('mxFit').checked;
    const edit={
      mode:s.mode,start:s.main.l,end:s.main.r,src_start:replace?s.src.l:0,src_end:replace&&s.src.r!==s.src.len?s.src.r:0,
      offset:silent||fit?0:Math.round(n('mxShift')*48),
      gain:silent||move?0:n('mxGain'),tempo:silent||move||fit?1:n('mxTempo'),
      pitch:silent||move?0:n('mxPitch'),fade:Math.round(n('mxFade')*48),
      fit,normalize:replace&&$('mxLevel').checked,trim:replace&&$('mxTrim').checked,match_pitch:replace&&$('mxAutoPitch').checked
    };
    if(edit.fade<0||edit.fade>4800)throw Error('Длительность шва от 0 до 100 мс');
    if(move&&!edit.offset)throw Error('Сдвинь фрагмент или укажи сдвиг в миллисекундах');
    if(s.mode==='adjust'&&!edit.gain&&!edit.offset&&!edit.pitch&&edit.tempo===1)throw Error('Измени громкость, высоту, темп или сдвиг');
    const note=(replace?getWords(s.src):getWords(s.main)).map(w=>w.text).join(' ').slice(0,200);
    return {edit,donor:replace?s.loaded:'',note}
  }
  function busyMix(value){
    session.busy=value;
    for(const id of ['mxTry','mxApply','mxUndo','mxRedo','mxPublish','mxReopen'])$(id).disabled=value;
    if(!value)historyUI();
  }
  function historyUI(){
    const s=session;
    $('mxUndo').disabled=!s.index;
    $('mxRedo').disabled=s.index>=s.steps.length;
    $('mxPublish').disabled=!s.index||!s.digest;
    $('mxHistoryTitle').textContent='Правки · '+s.index+' / 64';
    $('mxHistory').innerHTML=s.steps.map((x,i)=>'<button title="'+esc(x.note||labels[x.edit.mode])+'" data-idx="'+(i+1)+'" class="'+(i<s.index?'active':'')+'">'+(i+1)+' · '+labels[x.edit.mode]+' · '+num(ms(x.edit.start))+' мс</button>').join('');
    $('mxHistory').hidden=!s.steps.length;
    $('mxReport').textContent=s.index?reportText(s.reports.at(-1)):'Выдели часть записи, настрой правку и прослушай переход.';
    if(s.index)$('mxHistory').children[s.index-1]?.scrollIntoView({block:'nearest',inline:'nearest'});
  }
  function reportText(r){
    return 'Темп '+num(Math.round(r.tempo*100)/100)+'× · '+num(Math.round(r.gain*10)/10)+' дБ · тон '+num(Math.round(r.pitch*10)/10)+' пт · шов '+num(ms(r.fade))+' мс. '+r.warnings.join(' ');
  }
  function revisedWords(s){
    let words=s.baseWords.slice();
    for(let i=0;i<s.index;i++){
      const r=s.reports[i],step=s.steps[i];
      const input=step.donor?(
        step.donor.startsWith('part:')?s.parts.find(p=>'part:'+p.id===step.donor)?.transcript:
        entry.takes.find(t=>'take:'+t.id===step.donor)?.transcript):null;
      const source=step.donor?(input?.words||[]).map(w=>({l:Math.round(w.start*hz),r:Math.round(w.end*hz),text:w.text})):words;
      const shift=p=>clamp(Math.round(r.dst_start+(p-r.src_start)/r.tempo),r.dst_start,r.dst_end);
      const added=step.edit.mode==='mute'?[]:source.filter(w=>(w.l+w.r)/2>=r.src_start&&(w.l+w.r)/2<r.src_end)
        .map(w=>({text:w.text,l:shift(w.l),r:shift(w.r)})).filter(w=>w.r>w.l);
      words=words.filter(w=>(w.l+w.r)/2<r.start||(w.l+w.r)/2>=r.end).concat(added).sort((a,b)=>a.l-b.l);
    }
    s.main.words=words;s.main.anchor=null;refreshWords(s.main);
  }
  async function render(s,steps){
    if(!steps.length)return {buffer:s.base,reports:[],digest:null};
    const recipe={base:s.take.id,steps};
    const key=JSON.stringify(recipe);
    if(s.cached?.key===key)return s.cached;
    const packet=await api('preview',{id:s.id,recipe});
    const bytes=new DataView(packet).getUint32(0,true);
    const {reports,digest}=JSON.parse(new TextDecoder().decode(packet.slice(4,4+bytes)));
    const buffer=await decode(packet.slice(4+bytes));
    s.cached={key,buffer,reports,digest};
    return s.cached;
  }
  async function change(action,index){
    const s=session;
    if(s.busy||!s.base)return;
    const testing=action==='try',adding=testing||action==='add';
    const steps=adding?s.steps.slice(0,s.index):s.steps.slice(0,index);
    halt();busyMix(true);message('Собираю монтаж…');
    try{
      if(adding)steps.push(newStep());
      const work=await render(s,steps);
      if(!live(s))return;
      if(testing){
        message('Проба без сохранения. '+reportText(work.reports.at(-1)));
        await listen(s.main,'around',work.buffer);
        return;
      }
      if(adding)s.steps=steps;
      s.index=steps.length;s.main.buffer=work.buffer;s.digest=work.digest;s.reports=work.reports;
      setBefore(false);
      const last=s.reports.at(-1);
      if(last){s.main.l=last.dst_start;s.main.r=last.dst_end}
      revisedWords(s);
      selection(s.main,true);
      defaults();
      if(action!=='restore')persist(s);
      message(adding?'Применено. Можно править следующий фрагмент.':'Дорожка обновлена.');
      if(adding)await listen(s.main,'around');
    }catch(e){if(live(s))message(e.message,true)}
    finally{if(live(s))busyMix(false)}
  }
  function randomStyle(style,i){
    if(valOf('mxEngine')!=='ZONOS3-Mini')return style;
    const parts=style.split(/[,;\n]/).filter(t=>t.trim()&&!/^\s*seed=/i.test(t));
    const seed=style.match(/(?:^|[,;\n])\s*seed=(\d+)/i);
    const next=seed?(Number(seed[1])+i)%2147483648:crypto.getRandomValues(new Uint32Array(1))[0]>>>1;
    return [...parts,'seed='+next].join(', ');
  }
  async function generate(){
    const s=session;
    const fragment={base:s.take.id,start:s.main.l,end:s.main.r,text:valOf('mxPrompt').trim(),reference:valOf('mxVoice'),engine:valOf('mxEngine')};
    if(!fragment.text){message('Напиши только слова для вставки.',true);return}
    const count=n('mxCount'),style=valOf('mxStyle');
    if($('mxContext').checked){
      const chosen=getWords(s.main),all=s.main.words;
      if(!chosen.length){message('Для контекста выбери слово на размеченной дорожке.',true);return}
      const from=all.indexOf(chosen[0]),to=from+chosen.length;
      const left=all.slice(Math.max(0,from-3),from).map(w=>w.text),right=all.slice(to,to+3).map(w=>w.text);
      const middle=fragment.text.match(/[\p{L}\p{N}]+/gu)||[];
      if(!middle.length||!left.length&&!right.length){message('Нужны новые слова и хотя бы одно соседнее.',true);return}
      fragment.context=[left.length,left.length+middle.length];
      fragment.text=[...left,...middle,...right].join(' ')+'.';
    }
    $('mxGenerate').disabled=true;
    try{
      for(let i=0;i<count;i++){
        const key=await api('fragment',{id:s.id,fragment:{...fragment,style:randomStyle(style,i)}});
        s.pending.add(key);
      }
      if(live(s)){
        $('mxProgress').textContent='В очереди · '+s.pending.size+'. Можно продолжить монтаж.';
        message('После синтеза выбери вариант в разделе «Вставка».');
        poll();
      }
    }finally{if(live(s))$('mxGenerate').disabled=false}
  }
  window.montageFinished=async finished=>{
    const s=session;
    if(!s||!live(s))return;
    const mine=finished.filter(j=>j.line===s.id&&s.pending.has(j.key));
    if(!mine.length)return;
    for(const j of mine)s.pending.delete(j.key);
    const done=mine.find(j=>j.state==='done');
    const failed=mine.find(j=>j.state==='failed');
    if(done)await loadParts(s,done.key);
    if(live(s))$('mxProgress').textContent=(failed?failed.message:done?'Новая вставка готова.':'Отменено.')+(s.pending.size?' Осталось '+s.pending.size:'');
  };
  async function publish(){
    const s=session;
    if(s.busy||!s.digest||!s.index)return;
    halt();busyMix(true);
    try{
      await api('montage',{id:s.id,recipe:{base:s.take.id,steps:s.steps.slice(0,s.index)},digest:s.digest,text:valOf('mxText')});
      if(!live(s))return;
      dialog.close();notice('Сохраняю новую версию. Проверяю звук и текст.');poll()
    }catch(e){if(live(s)){message(e.message,true);busyMix(false)}}
  }
function bind(s){
    const t=s.main;
    $('mxPlay').innerHTML=startIcon+' Выделение';
    $('mxPlay').onclick=()=>playerNode?halt():listen(t);
    $('mxNear').onclick=()=>listen(t,'around');
    $('mxWhole').onclick=()=>listen(t,'all');
    $('mxLoop').innerHTML=svg('loop');
    $('mxLoop').onclick=()=>{s.loop=!s.loop;$('mxLoop').classList.toggle('active',s.loop);if(playerNode)halt()};
    $('mxBefore').onclick=()=>{setBefore(true);listen(t,'around')};
    $('mxAfter').onclick=()=>{setBefore(false);listen(t,'around')};
    $('mxZoom').onclick=()=>zoom(t,(t.r-t.l)*1.25);
    $('mxPlus').onclick=()=>zoom(t,(t.to-t.from)/2);
    $('mxMinus').onclick=()=>zoom(t,(t.to-t.from)*2);
    $('mxAll').onclick=()=>{t.l=0;t.r=t.len;zoom(t,t.len);selection(t,true)};
    $('mxZoomBar').oninput=()=>{const span=t.to-t.from;zoom(t,span,(t.len-span)*n('mxZoomBar')/1000+span/2)};
    $('mxSnap').onclick=()=>{t.l=quiet(t,t.l,0,t.r-1,4800);t.r=quiet(t,t.r,t.l+1,t.len,4800);selection(t,true)};
    $('mxSolo').onclick=()=>listen(s.src);
    $('mxEntire').onclick=()=>{s.src.l=0;s.src.r=s.src.len;selection(s.src)};
    $('mxMirror').onclick=()=>{s.src.l=Math.min(t.l,s.src.len-1);s.src.r=Math.min(s.src.len,t.r);selection(s.src)};
    $('mxSource').onchange=()=>loadSource(s);
    for(const b of dialog.querySelectorAll('[data-mode]'))b.onclick=()=>mode(b.dataset.mode);
    $('mxOther').onclick=async()=>{
      showSynth(false);
      if(!$('mxSource').options.length)await loadParts(s);
      if(!live(s))return;
      const d=entry.takes.find(take=>take.id!==s.take.id)||s.take;
      val('mxSource','take:'+d.id);await loadSource(s);
    };
    $('mxSynth').onclick=()=>{showSynth(true);$('mxPrompt').focus()};
    $('mxEngine').onchange=()=>{
      const k=valOf('mxEngine')==='VoxCPM2'?'style':'zonos_style';
      val('mxStyle',s.take.draft[k]||'');
      $('mxStyle').placeholder=k==='style'?'Подача по описанию':'Спокойно, радость, seed=7…';
      const qwen=valOf('mxEngine')==='Qwen3-TTS';
      $('mxStyle').disabled=qwen;
      if(qwen){val('mxStyle','');$('mxStyle').placeholder='Подача по образцу голоса'}
      const auto=[...$('mxVoice').options].find(o=>o.value==='');
      if(auto)auto.textContent=qwen?'Авто · оригинал реплики':'Без образца';
      const status=info.models[valOf('mxEngine')];
      $('mxGenerate').disabled=!status.startsWith('OK');
      $('mxProgress').textContent=status.startsWith('OK')?'':status;
    };
    $('mxVoice').innerHTML=$('reference').innerHTML;
    $('mxVoice').add(new Option('Голос текущего дубля','base'),0);
    val('mxVoice',s.take.reference&&[...$('mxVoice').options].some(o=>o.value===s.take.reference)?s.take.reference:'base');
    if(info.models[s.take.source]?.startsWith('OK'))val('mxEngine',s.take.source);
    $('mxEngine').onchange();
    $('mxGenerate').onclick=generate;
    $('mxFile').onclick=()=>$('mxFileInput').click();
    $('mxFileInput').onchange=()=>{
      const box=$('mxFileInput'),f=box.files[0];box.value='';if(f)importPart(s,f);
    };
    $('mxDefaults').onclick=defaults;
    for(const id of ['mxTempo','mxShift','mxFit','mxTrim'])$(id).oninput=explain;
    for(const b of dialog.querySelectorAll('[data-nudge]'))b.onclick=()=>{val('mxShift',n('mxShift')+Number(b.dataset.nudge));explain()};
    $('mxTry').onclick=()=>change('try');
    $('mxApply').onclick=()=>change('add');
    $('mxHistory').onclick=e=>{if(e.target.dataset.idx)change('history',+e.target.dataset.idx)};
    $('mxUndo').onclick=()=>change('history',s.index-1);
    $('mxRedo').onclick=()=>change('history',s.index+1);
    $('mxPublish').onclick=publish;
    $('mxReopen').hidden=!s.take.montage;
    $('mxReopen').onclick=async()=>{
      const m=s.take.montage;
      const base=entry.takes.find(take=>take.id===m.recipe.base);
      if(!base){message('Нет исходного дубля',true);return}
      if(s.index&&!confirm('Заменить текущие правки сохранённым монтажом?'))return;
      await open(base,m.recipe.steps,valOf('mxText'));
    };
    $('mxUseWords').disabled=!s.baseWords.length;
    $('mxUseWords').onclick=()=>{
      const words=t.words.map(w=>w.text).join(' ');
      if(words){val('mxText',words[0].toUpperCase()+words.slice(1)+'.');showIssues();persist(s)}
    };
    $('mxText').oninput=showIssues;
    $('mxText').onchange=()=>persist(s);
    bindTrack(s.main);bindTrack(s.src);
    s.observer=new ResizeObserver(()=>{if(live(s)){draw(s.main);draw(s.src)}});
    s.observer.observe($('mxCanvas'));s.observer.observe($('mxDonorCanvas'));
  }
  async function importPart(s,file){
    if(file.size>63*1024*1024){message('Максимальный размер вставки 63 МиБ.',true);return}
    if(s.mode!=='replace')mode('replace');
    const fragment={base:s.take.id,start:s.main.l,end:s.main.r,engine:valOf('mxEngine'),text:valOf('mxPrompt').trim().slice(0,500)||file.name,style:'',reference:''};
    const key=await api('importPart',{id:s.id,fragment},file);
    s.pending.add(key);
    if(live(s)){message('Готовлю вставку WAV…');poll()}
  }
  dialog.addEventListener('drop',e=>{
    if(!session||!live(session)||!e.dataTransfer.files[0])return;
    e.preventDefault();e.stopPropagation();importPart(session,e.dataTransfer.files[0]);
  });
  let savingDraft=Promise.resolve();
  function persist(s){
    if(!live(s)||!s.base)return;
    const data={steps:s.steps,index:s.index,text:valOf('mxText'),selection:[s.main.l,s.main.r]};
    const args={id:s.id,base:s.take.id,data};
    $('mxSaved').textContent='Сохраняю черновик…';
    $('mxRestore').hidden=true;
    savingDraft=savingDraft.then(()=>api('montageDraft',args)).then(()=>{
      if(live(s))$('mxSaved').textContent='Черновик сохранён';
    }).catch(e=>{if(live(s)){$('mxSaved').textContent='Не сохранено';message(e.message,true)}});
  }
  async function restoreOffer(s){
    await savingDraft;
    const saved=await api('montageDraft',{id:s.id,base:s.take.id});
    if(!live(s)||!saved||s.steps.length)return;
    const restore=$('mxRestore');
    restore.hidden=false;
    restore.textContent='Черновик · '+saved.index+' прав.';
    restore.onclick=async()=>{
      if(s.busy)return;
      restore.disabled=true;
      try{
        await loadParts(s);
        if(!live(s))return;
        s.steps=saved.steps;val('mxText',saved.text);
        await change('restore',saved.index);
        if(!live(s)||s.index!==saved.index)return;
        [s.main.l,s.main.r]=saved.selection;selection(s.main,true);
        restore.hidden=true;
        $('mxSaved').textContent='Восстановлен черновик';
      }finally{restore.disabled=false}
    };
  }
  function teardown(){
    halt();session?.observer?.disconnect();session=null;
    dialog.classList.remove('mixing');
  }
  async function open(current,steps=[],text=current.draft.text){
    stop();teardown();
    const s=session={id:row.id,take:current,index:0,steps,main:fallback(),src:fallback(),mode:'adjust',reports:[],parts:[],pending:new Set(),loading:0};
    dialog.classList.add('mixing');
    modal('edit','Монтаж реплики',markup);
    dialog.scrollTop=0;
    $('mxTitle').textContent='Дубль '+(entry.takes.indexOf(current)+1)+' · '+current.source;
    val('mxText',text);
    message('Загружаю дорожку…');
    try{
      const data=await load(s.id,current.id);
      if(!live(s))return;
      fill(s.main,data,current.transcript);s.base=data;s.baseWords=s.main.words.slice();
      bind(s);showSynth(true);
      refreshWords(s.main);selection(s.main,true);
      mode('adjust');historyUI();
      if(steps.length){
        await loadParts(s);
        if(live(s))await change('restore',s.steps.length);
      }else await restoreOffer(s);
    }catch(e){if(live(s))message(e.message,true)}
  }
  $('cutBtn').onclick=async()=>{
    if(!take)return;
    const base=take;await save();if(base===take)await open(base)
  };
  dialog.addEventListener('close',teardown);
  dialog.addEventListener('keydown',e=>{
    if(!session||!live(session)||['INPUT','TEXTAREA','SELECT'].includes(e.target.tagName))return;
    if(e.code==='Space'){e.preventDefault();$('mxPlay').click()}
    if(e.code==='KeyA')$('mxBefore').click();
    if(e.code==='KeyB')$('mxAfter').click();
    if(e.ctrlKey&&['KeyZ','KeyY'].includes(e.code)){e.preventDefault();$(e.code==='KeyY'||e.shiftKey?'mxRedo':'mxUndo').click()}
    if(session.mode==='move'&&['ArrowLeft','ArrowRight'].includes(e.key)){
      e.preventDefault();val('mxShift',n('mxShift')+(e.shiftKey?10:1)*(e.key==='ArrowRight'?1:-1));explain()
    }
  });
})();

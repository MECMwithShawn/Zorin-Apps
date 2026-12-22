// File-based UI state tests. No browser, WebView, desktop, or display is started.
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const assert=require('node:assert/strict');
const {test}=require('node:test');
const root=path.resolve(__dirname,'..');
const html=fs.readFileSync(path.join(root,'ui/index.html'),'utf8');
const source=fs.readFileSync(path.join(root,'ui/app.js'),'utf8');
function element(id){return {id,value:'',textContent:'',disabled:false,hidden:false,checked:false,children:[],classList:{toggle(){}},replaceChildren(){this.children=[];},append(...children){this.children.push(...children);},setAttribute(){},removeAttribute(){},addEventListener(){},matches(){return false;},showModal(){},close(){}};}
async function harness(){
  const elements=new Map([...html.matchAll(/id="([^"]+)"/g)].map(m=>[m[1],element(m[1])]));
  elements.get('alert').hidden=true;
  const state={job:{id:'idle',running:false,phase:'idle',message:'Ready',completed:0,total:0,result:null},archive:null,sources:[],engine:'7-Zip 26.04',output:null};
  const calls=[];
  const context={console,document:{getElementById(id){assert.ok(elements.has(id),`Missing HTML element: ${id}`);return elements.get(id);},createElement:()=>element(''),createTextNode:text=>text,addEventListener(){}},window:{},setInterval(){},fetch:async(url,options)=>{calls.push({url,data:JSON.parse(options.body)});return {ok:true,json:async()=>structuredClone(state)};}};
  vm.createContext(context);vm.runInContext(source,context);
  await new Promise(resolve=>setImmediate(resolve));
  return {elements,state,calls,context,run:code=>vm.runInContext(code,context)};
}
test('idle startup enables file pickers and requires sources before creation',async()=>{
  const h=await harness();assert.equal(h.elements.get('open-button').disabled,false);assert.equal(h.elements.get('pick-files').disabled,false);assert.equal(h.elements.get('create-button').disabled,true);assert.equal(h.elements.get('alert').hidden,true);
});

test('RAR creation explains its dependency and only gates the RAR create action',async()=>{
  const h=await harness();h.state.sources=['C:\\hello.txt'];h.state.rar_available=false;
  await h.run('refresh()');h.elements.get('format-rar').onclick();
  assert.equal(h.elements.get('format-rar').disabled,false);
  assert.equal(h.elements.get('create-button').disabled,true);
  assert.match(h.elements.get('format-note').textContent,/Install WinRAR/);
  assert.equal(h.elements.get('open-button').disabled,false);
  h.elements.get('format-zip').onclick();assert.equal(h.elements.get('create-button').disabled,false);
  h.elements.get('format-rar').onclick();h.state.rar_available=true;await h.run('refresh()');
  assert.equal(h.elements.get('create-button').disabled,false);
  assert.match(h.elements.get('format-note').textContent,/installed WinRAR/);
});

test('RAR create sends the selected format, level and password',async()=>{
  const h=await harness();h.state.sources=['C:\\hello.txt'];h.state.rar_available=true;
  await h.run('refresh()');h.elements.get('format-rar').onclick();
  h.elements.get('compression').value='9';
  h.elements.get('create-password').value='test';h.elements.get('confirm-password').value='test';
  await h.elements.get('create-button').onclick();
  assert.deepEqual(h.calls.find(c=>c.url==='/api/create').data,{format:'rar',level:9,password:'test'});
});

for(const id of ['open-button','pick-files','pick-folder','create-button','extract-button','extract-selected']){
  test(`${id}: waiting for a picker is explained and cancelling releases controls`,async()=>{
    const h=await harness();h.state.archive='C:\\fixture.zip';h.state.sources=['C:\\hello.txt'];
    await h.run('refresh()');h.run("selection.add('hello.txt');controls()");
    const statusFetch=h.context.fetch;let finishPicker;let pickerCalls=0;
    h.context.fetch=(url,options)=>{
      if(url==='/api/status')return statusFetch(url,options);
      pickerCalls++;
      return new Promise(resolve=>{finishPicker=()=>resolve({ok:true,json:async()=>({cancelled:true})});});
    };
    const request=h.elements.get(id).onclick();
    assert.equal(h.elements.get('open-button').disabled,true);
    assert.equal(h.elements.get('request-status').hidden,false);
    assert.match(h.elements.get('request-status').textContent,/Choose.*cancel to return/);
    await h.elements.get(id).onclick();await h.run('refresh()');
    assert.equal(pickerCalls,1,'repeated actions cannot open another picker');
    finishPicker();await request;
    for(const control of ['open-button','pick-files','pick-folder','format-zip','format-7z','compression','create-password','confirm-password','archive-password']){
      assert.equal(h.elements.get(control).disabled,false,`${control} remains available after cancellation`);
    }
    assert.equal(h.elements.get('request-status').hidden,true);
    assert.equal(h.elements.get('alert').hidden,true);
  });
}
test('job completion and request errors release controls',async()=>{
  const h=await harness();h.state.job.running=true;h.state.job.phase='working';await h.run('refresh()');assert.equal(h.elements.get('open-button').disabled,true);assert.equal(h.elements.get('cancel-button').disabled,false);
  h.state.job.running=false;h.state.job.phase='error';h.state.job.message='Wrong password';await h.run('refresh()');assert.equal(h.elements.get('open-button').disabled,false);
  await h.run("action(async()=>{throw Error('Test failure');})");assert.equal(h.elements.get('open-button').disabled,false);assert.equal(h.elements.get('alert-message').textContent,'Test failure');
});
test('polling cannot restore an old archive while a new action is pending',async()=>{
  const h=await harness();h.state.archive='C:\\old.zip';h.run("pending=true;setArchive('C:\\\\new.zip');");await h.run('refresh()');assert.equal(h.run('archive'),'C:\\new.zip');
  h.run('pending=false');await h.run('refresh()');assert.equal(h.run('archive'),'C:\\old.zip');
});
test('archive filenames are rendered as text and filtering preserves the selection',async()=>{
  const h=await harness();h.state.archive='C:\\fixture.zip';h.state.job={id:'fixture',running:false,phase:'done',message:'Complete',completed:0,total:0,result:{kind:'list',path:h.state.archive,bytes:10,entries:[{path:'<img src=x onerror=alert(1)>.txt',size:4,modified:'',directory:false,encrypted:false}]}};
  await h.run('refresh()');assert.equal(h.elements.get('entries').children.length,1);const name=h.elements.get('entries').children[0].children[1];assert.equal(name.children[1],'<img src=x onerror=alert(1)>.txt');
  h.run("selection.add(entries[0].path)");h.elements.get('search').value='missing';h.run('renderEntries()');assert.equal(h.elements.get('entries').children.length,0);assert.equal(h.run('selection.size'),1);
});
test('completed output is consumed once and dismissal survives polling',async()=>{
  const h=await harness();h.state.job={id:'fixture',running:false,phase:'done',message:'Complete',completed:1,total:1,result:{kind:'test'}};
  await h.run('refresh()');assert.match(h.elements.get('operation-message').textContent,/Integrity test passed/);h.elements.get('dismiss-button').onclick();await h.run('refresh()');assert.equal(h.elements.get('operation').hidden,true);assert.match(h.elements.get('operation-message').textContent,/Integrity test passed/);
});

for(const actionId of ['create-button','extract-button','extract-selected']){
  test(`${actionId}: cancelling after creation preserves form, password and selection`,async()=>{
    const h=await harness();h.state.sources=['C:\\hello.txt'];h.state.rar_available=true;
    h.state.archive='C:\\created.rar';
    h.state.job={id:'created-job',running:false,phase:'done',message:'Complete',result:{kind:'create',path:h.state.archive,entries:[]}};
    h.elements.get('create-password').value='original-password';await h.run('refresh()');
    h.elements.get('nav-create').onclick();h.elements.get('create-password').value='next-password';h.elements.get('confirm-password').value='next-password';
    h.run("selection.add('hello.txt');controls()");
    const statusFetch=h.context.fetch;
    h.context.fetch=(url,options)=>url==='/api/status'?statusFetch(url,options):Promise.resolve({ok:true,json:async()=>({cancelled:true})});
    await h.elements.get(actionId).onclick();
    assert.equal(h.elements.get('create-view').hidden,false);
    assert.equal(h.elements.get('create-password').value,'next-password');
    assert.equal(h.elements.get('archive-password').value,'original-password');
    assert.equal(h.run('selection.size'),1);
    assert.equal(h.elements.get('create-button').disabled,false);
  });
}
test('distinct jobs with identical results are each consumed once',async()=>{
  const h=await harness();h.state.archive='C:\\same.zip';
  h.state.job={id:'first',running:false,phase:'done',message:'Complete',result:{kind:'list',path:h.state.archive,entries:[]}};
  await h.run('refresh()');h.run("selection.add('old')");await h.run('refresh()');assert.equal(h.run('selection.size'),1);
  h.state.job.id='second';await h.run('refresh()');assert.equal(h.run('selection.size'),0);
});

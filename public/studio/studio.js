import { $, api, button, formAction, geometryDetails, wallThicknessPanel, jobStates, activeJobs, input, link, methods, modelViewer, money, node, show } from './ui.js?v=geometry-details';

const root = '/api/studio';
const path = (id,sub='') => root + '/projects/' + id + sub;
let config, current, page=1, selecting, viewing, poll, search, editDirty=false;
let displayedVersions=[];
let printFonts=[];
let productionProfiles=[];
let generateKey = crypto.randomUUID();
let generationAttempt;
let conversationKey = crypto.randomUUID();
const units = { metric:1, imperial:25.4 };
const mainFields = [
    ['product_name','Product name'],['purpose','Intended use'],['material','Material'],
    ['primary_color','Colour'],['height_mm','Height'],['width_mm','Width'],['depth_mm','Depth'],
    ['target_weight_g','Target weight'],['quantity','Quantity'],
];
const extraFields = [
    ['category','Category'],['functional_requirements','Functional requirements'],['length_mm','Length'],
    ['diameter_mm','Diameter'],['thickness_mm','Thickness'],['additional_colors','Additional colours'],
    ['surface_finish','Finish'],['strength','Strength'],['flexibility','Flexibility'],['load_requirements','Load requirements'],
    ['infill','Infill'],['layer_quality','Layer quality'],['engraving','Engraving'],['embossing','Embossing'],
    ['personalized_text','Personalized text'],['logo_reference','Logo reference'],['budget_cents','Budget (CAD)'],['instructions','Additional instructions'],
];
const fieldMap = new Map();
const requestTypes = { professional:'Professional design', manufacturing:'Manufacturing quotation' };

function factor(name, unit) {
    if (name.endsWith('_mm')) return units[unit];
    if (name==='target_weight_g') return unit === 'imperial' ? 28.349523125 : 1;
    if (name==='budget_cents') return 100;
    return 1;
}
function fields() {
    for (const [list,target] of [[mainFields,'spec-fields'],[extraFields,'extra-fields']]) {
        for (const [name,title] of list) {
            const numeric=name.endsWith('_mm')||['target_weight_g','quantity','budget_cents'].includes(name);
            const multiline=['instructions','functional_requirements'].includes(name);
            const [label,field]=input(title,numeric?'number':multiline?'textarea':'text',{name});
            if (numeric) { field.min='0'; field.step='any'; }
            else field.maxLength=multiline?1200:180;
            if (multiline) label.className='wide';
            $(target).append(label);
            fieldMap.set(name,{field,label,numeric,title});
        }
    }
}

let lastUnit='metric';
function updateUnits(convert) {
    const next=$('units').value;
    for(const [name,entry] of fieldMap){
        const suffix=name.endsWith('_mm')?(next==='metric'?' (mm)':' (in)')
            : name==='target_weight_g'?(next==='metric'?' (g)':' (oz)'):'';
        entry.label.firstChild.textContent=entry.title+suffix;
        if (convert&&entry.numeric&&entry.field.value){
            entry.field.value=Number((Number(entry.field.value)*factor(name,lastUnit)/factor(name,next)).toFixed(4));
        }
    }
    lastUnit=next;
}
function collectSpec() {
    const result={};
    for(const [name,{field,numeric}] of fieldMap){
        const value=field.value.trim();
        if(value) result[name]=numeric?Math.round(Number(value)*factor(name,lastUnit)):value;
    }
    return result;
}
function populateSpec(project){
    $('specification').elements.title.value=project.title;
    $('specification').elements.generation_opt_in.checked=project.generation_opt_in;
    for(const [name,{field,numeric}] of fieldMap){
        const value=project.specification[name];
        field.value=value===undefined?'':numeric?Number((value/factor(name,lastUnit)).toFixed(4)):value;
    }
    editDirty=false;
}
async function list() {
    const query=new URLSearchParams({page,q:$('project-search').value,state:$('project-filter').value});
    const result=await api(root+'/projects?'+query);
    const items=result.items.map(project=>{
        const b=button(project.title,()=>select(project.id,true));
        if(project.id===current?.id) b.setAttribute('aria-current','true');
        return b;
    });
    $('project-list').replaceChildren(...(items.length?items:[node('p','No projects here yet.')]));
    const paging=[];
    if(page>1)paging.push(button('Previous',()=>{page--;return list();}));
    if(result.has_more)paging.push(button('Next',()=>{page++;return list();}));
    $('project-pages').replaceChildren(...paging);
}
function updateCredits(){
    const expiry=config.free_expires_at?new Date(config.free_expires_at):null;
    const time=expiry?new Intl.DateTimeFormat(undefined,{dateStyle:'medium',timeStyle:'short'}).format(expiry):'';
    const expiryLabel=expiry?' · '+(expiry>Date.now()?'Free allowance ends ':'Free allowance ended ')+time:'';
    $('credits').textContent=config.free+' free generations remaining · '+config.granted+' additional credits'+expiryLabel;
}
async function refreshOptions(){
    config=await api(root);
    updateCredits();
}
function clearViewer(){
    viewing?.abort();
    viewing=undefined;
    $('viewer').replaceChildren();
    $('viewer').hidden=true;
    $('version-comparison').replaceChildren();
    $('version-comparison').hidden=true;
    displayedVersions=[];
    $('version-tools').replaceChildren();
    $('model-status').textContent='';
}
async function select(id,userAction=false){
    if(userAction&&editDirty&&!confirm('Leave the unsaved specification?')) return;
    selecting?.abort();
    const token=new AbortController();
    selecting=token;
    try {
        const project=await api(path(id),{signal:token.signal});
        if(selecting!==token) return;
        const previous=current;
        if(previous?.id!==id) {
            clearViewer();
            $('conversation').reset();
            $('generate').reset();
            generateKey=crypto.randomUUID();
            generationAttempt=undefined;
        }
        if(displayedVersions.some(version=>!project.versions.some(v=>v.id===version&&v.can_preview))) clearViewer();
        current=project;
        if(userAction){
            const url=new URL(location.href);
            url.searchParams.delete('product');url.searchParams.delete('variant');url.searchParams.set('project',id);
            history.replaceState(null,'',url);
            for(const b of $('project-list').children) b.toggleAttribute('aria-current',b.textContent===project.title);
        }
        $('project').hidden=false;$('empty').hidden=true;$('create').hidden=true;
        if(previous?.id!==id||(!editDirty&&previous?.revision!==project.revision)) populateSpec(project);
        render(previous?.id!==id);
    } catch(error){if(error.name!=='AbortError')throw error;}
}
async function refresh(){
    if(current) await select(current.id);
    await refreshOptions();
}
function projectActions(project){
    const setState=async state=>{
        if(state==='deleted'&&!confirm('Delete this project and schedule eligible files for removal?'))return;
        await api(path(project.id,'/state'),{method:'PATCH',body:{state}});
        if(state==='deleted'){
            current=null;clearViewer();$('project').hidden=true;$('empty').hidden=false;
            history.replaceState(null,'','/studio/');
        } else await select(project.id);
        await list();
    };
    const actions=[
        button(project.state==='archived'?'Restore project':'Archive project',()=>setState(project.state==='archived'?'draft':'archived')),
        button('Duplicate specification',async()=>{const data=await api(path(project.id,'/duplicate'),{method:'POST'});await list();await select(data.id,true);}),
        button('Delete project',()=>setState('deleted')),
    ];
    $('project-actions').replaceChildren(...actions);
}
function renderMessages(project){
    const list=$('messages');
    const signature=project.messages.map(m=>m.id).join();
    if(list.dataset.signature===signature&&list.dataset.project===project.id)return;
    list.dataset.signature=signature;list.dataset.project=project.id;
    const items=project.messages.map(message=>{
        const element=node('div',undefined,'message '+message.role);
        const speaker=message.role==='customer'?'You':message.role==='staff'?'Design team':config.assistant_name;
        element.append(node('small',speaker),document.createTextNode(message.body));
        return element;
    });
    list.replaceChildren(...(items.length?items:[node('p',config.welcome)]));
    list.scrollTop=list.scrollHeight;
}
function files(project, fresh){
    if(!fresh&&$('file-list').dataset.signature===project.files.map(f=>f.id).join())return;
    $('file-list').dataset.signature=project.files.map(f=>f.id).join();
    const list=project.files.map(file=>{
        const item=node('div',undefined,'record');
        item.append(link(file.name,path(project.id,'/files/'+file.id)));
        if(file.kind==='reference'&&project.state==='draft'){
            item.append(' ',button('Remove',async()=>{
                await api(path(project.id,'/files/'+file.id),{method:'DELETE'}); await refresh();
            }));
        }
        return item;
    });
    $('file-list').replaceChildren(...list);
    const imageFiles=project.files.filter(f=>f.kind==='reference');
    $('conversation-files').hidden=imageFiles.length===0;
    $('conversation-files').replaceChildren(node('legend','Reference images to include'),
        ...imageFiles.map(f=>{
            const [label,check]=input(f.name,'checkbox',{name:'reference',value:f.id});
            label.className='check';check.checked=imageFiles.length===1;return label;
        }));
    buildViews(project);
}
function buildViews(project) {
    const choices=project.files.filter(f=>f.kind==='reference');
    const operation=$('generation-method').value;
    const views=operation==='image'?['reference']:operation==='multiview'?['front','left','back','right']:[];
    const previous=Object.fromEntries([...$('views').querySelectorAll('select')].map(s=>[s.name,s.value]));
    const elements=views.map((name,i)=>{
        const [label,select]=input(name[0].toUpperCase()+name.slice(1),'select',{name});
        select.append(new Option('Select a reference',''));
        for(const file of choices) select.add(new Option(file.name,file.id));
        select.required=operation==='image'||name==='front';
        select.value=previous[name]??(select.required?choices[i]?.id??'':'');
        return label;
    });
    $('views').replaceChildren(...elements);
    $('generation-guidance').textContent=operation==='text'
        ? 'Tripo uses the saved specification and any added instructions to create a model.'
        : 'Tripo uses the selected images for geometry. Written instructions are retained for safety review and staff.';
    const questions=$('required-design-questions');
    const requirements={...config.required_design_questions,...config.required_design_questions_by_method?.[operation]};
    const missing=Object.entries(requirements).filter(([field])=>!project.specification?.[field])
        .map(([,question])=>node('li',question));
    questions.replaceChildren(...missing);
    questions.hidden=missing.length===0;
}
function jobs(project){
    const rows=project.jobs.map(job=>{
        const text=jobStates[job.status]??job.status;
        const entry=node('div',undefined,'record');
        entry.append(node('p',(methods[job.operation]??processingNames[job.operation]??job.operation)+' · '+text));
        if(activeJobs.has(job.status)){
            const progress=node('progress');progress.max=100;progress.value=job.progress;
            progress.setAttribute('aria-label','Generation progress');entry.append(progress);
        }
        if(job.status==='queued') entry.append(button('Cancel queued generation',async()=>{
            await api(path(project.id,'/jobs/'+job.id+'/cancel'),{method:'POST'});await refresh();
        }));
        return entry;
    });
    $('jobs').replaceChildren(...(rows.length?rows:[node('p','No generations yet.')]));
}
async function preview(url, description, version){
    clearViewer();
    if(version)displayedVersions=[version];
    const controller=new AbortController();viewing=controller;
    $('viewer').hidden=false;
    $('model-status').textContent='Loading model…';
    try{
        const saved=current?.versions.find(item=>item.id===version);
        const dimensions=saved?.geometry?.coordinate_units==='mm'&&url===path(current.id,'/files/'+saved.file_id)
            ?saved.geometry.dimensions:undefined;
        const viewer=await modelViewer($('viewer'),url,$('version-tools'),controller.signal,dimensions);
        if(viewing===controller){
            $('model-status').textContent=description;
            return viewer;
        }
    }catch(error){
        if(viewing===controller&&error.name!=='AbortError'){clearViewer();throw error;}
    }
}
const processingNames={retopology:'Retopology',texturing:'Apply texture',format_conversion:'Convert print format',smart_uv:'Smart UV unwrap',print_check:'Check printability',print_repair:'Repair for printing',
    mesh_segmentation:'Segment model into parts',mesh_completion:'Complete segmented mesh'};

function processingForm(project,version){
    const available=Object.keys(processingNames).filter(operation=>config[operation]&&
        (operation!=='smart_uv'||(version.geometry?.triangles>=1&&version.geometry.triangles<=80000))&&
        (operation!=='mesh_segmentation'||version.geometry?.triangles>=1)&&
        (operation!=='mesh_completion'||version.can_complete_mesh));
    if(!config.tripo||!config.openai||!available.length)return null;
    const details=node('details');
    details.append(node('summary','Process this approved model'));
    const form=node('form');
    const [operationBox,operation]=input('Operation','select');
    operation.replaceChildren(...available.map(name=>new Option(processingNames[name],name)));
    const [facesBox,faces]=input('Target triangle count','number',{min:500,max:20000,step:1,value:5000});
    const [textureBox,texture]=input('Texture description','textarea',{maxLength:500});
    const [formatBox,format]=input('Export format','select');
    format.replaceChildren(new Option('STL','stl'),new Option('3MF','3mf'));
    const [sizeBox,size]=input('Longest side (mm)','number',{min:1,max:10000,step:1,value:100});
    const [bakeBox,bake]=input('Bake existing textures onto the new UV layout','checkbox',{checked:true});
    const [granularityBox,granularity]=input('Part detail','select');
    granularity.replaceChildren(new Option('Simple','simple'),new Option('Balanced','balanced'),new Option('Detailed','detailed'));
    granularity.value='balanced';
    const [connectivityBox,connectivity]=input('Split disconnected parts','checkbox',{checked:true});
    const [completionBox,completion]=input('Completion method','select');
    completion.replaceChildren(new Option('AI completion','ai_completion'),new Option('Quick hole fill','quick_cap'));
    const [partBox,parts]=input('Parts to complete (select none for all)','select',{
        multiple:true,size:5
    });
    partBox.hidden=true;
    const loadParts=button('Choose specific parts',async()=>{
        const result=await api(path(project.id,'/versions/'+version.id+'/completion-parts'));
        parts.replaceChildren(...result.parts.map(name=>new Option(name.replace('tripo_part_','Part '),name)));
        loadedParts=true;
        sync();
    });
    let loadedParts=false;
    const [codeBox,code]=input('Promotion codes, separated by commas (optional)','text',{maxLength:168});
    const [consentBox,consent]=input('Send this approved model to the processing provider','checkbox',{required:true});
    const submit=node('button');
    const sync=()=>{
        facesBox.hidden=operation.value!=='retopology';
        faces.required=!facesBox.hidden;
        textureBox.hidden=operation.value!=='texturing';
        texture.required=!textureBox.hidden;
        formatBox.hidden=operation.value!=='format_conversion';
        sizeBox.hidden=!['format_conversion','print_check','print_repair'].includes(operation.value);
        size.required=!sizeBox.hidden;
        codeBox.hidden=operation.value==='print_check';
        submit.textContent=operation.value==='print_check'?'Run printability check':'Review credit price';
        bakeBox.hidden=operation.value!=='smart_uv';
        granularityBox.hidden=connectivityBox.hidden=operation.value!=='mesh_segmentation';
        completionBox.hidden=loadParts.hidden=operation.value!=='mesh_completion';
        partBox.hidden=completionBox.hidden||!loadedParts;
        consentBox.firstChild.textContent=operation.value==='mesh_completion'
            ?'Use this segmentation task for Tripo mesh completion':'Send this approved model to the processing provider';
    };
    let key=crypto.randomUUID();
    form.addEventListener('input',()=>{key=crypto.randomUUID();sync();});
    sync();
    form.append(operationBox,facesBox,textureBox,formatBox,sizeBox,bakeBox,granularityBox,connectivityBox,
        completionBox,loadParts,partBox,codeBox,consentBox,submit);
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the specification before processing.');
        const name=operation.value;
        const partNames=name==='mesh_completion'?[...parts.selectedOptions].map(option=>option.value):[];
        if(partNames.length>16)throw new Error('Choose up to 16 parts or leave the selection empty to complete all parts.');
        const promo=name==='print_check'?'':code.value.trim();
        const id=key;
        const query=new URLSearchParams({operation:name});
        if(promo)query.set('promo_code',promo);
        const quote=await api(root+'/generation-prices?'+query);
        if(key!==id||current?.id!==project.id||current.revision!==project.revision)return;
        if(quote.authorized_units>quote.granted)throw new Error('You do not have enough generation credits for this operation.');
        if(name!=='print_check'&&!confirm('Use '+quote.authorized_units+' generation credits for '+processingNames[name]+'?'))return;
        await api(path(project.id,'/processing'),{method:'POST',body:{
            id,revision:project.revision,version:version.id,operation:name,consent:consent.checked,
            ...(name==='retopology'?{face_limit:Number(faces.value)}:{}),
            ...(name==='texturing'?{texture_prompt:texture.value.trim()}:{}),
            ...(name==='format_conversion'?{format:format.value,longest_side_mm:Number(size.value)}:{}),
            ...(name==='smart_uv'?{bake:bake.checked}:{}),
            ...(name==='mesh_segmentation'?{granularity:granularity.value,split_by_connectivity:connectivity.checked}:{}),
            ...(name==='mesh_completion'?{mode:completion.value,part_names:partNames}:{}),
            ...(name==='print_check'||name==='print_repair'?{longest_side_mm:Number(size.value)}:{}),
            promo_code:promo||null,promotion_version:quote.promotion_version,authorized_units:quote.authorized_units,
        }});
        await refresh();
        show('Model processing queued.');
    });
    details.append(form);
    return details;
}

function orientationForm(project,version){
    const panel=node('details');
    panel.append(node('summary','Rotate this model'));
    const form=node('form');
    const [axisLabel,axis]=input('Axis','select');
    const [turnLabel,turn]=input('Rotation','select');
    axis.replaceChildren(...['X','Y','Z'].map(name=>new Option(name,name.toLowerCase())));
    turn.replaceChildren(...[90,180,270].map((degrees,index)=>new Option(degrees+'°',index+1)));
    form.append(axisLabel,turnLabel,node('button','Create rotated version'));
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the specification before rotating this model.');
        await api(path(project.id,'/versions/'+version.id+'/orient'),{method:'POST',
            body:{revision:project.revision,axis:axis.value,quarter_turns:Number(turn.value)}});
        await refresh();
        show('Rotated version awaiting review.');
    });
    panel.append(form);
    return panel;
}

function positioningForm(project, version){
    const panel=node('details');
    panel.dataset.positionVersion=version.id;
    panel.append(node('summary','Position this model'));
    const form=node('form');
    const [placementLabel,placement]=input('Placement','select');
    placement.replaceChildren(new Option('Centre at the origin','center'),
        new Option('Centre on the build plate','build_plate'),new Option('Move by millimetres','translate'));
    const offsets=node('fieldset');
    const fields=['X','Y','Z'].map(axis=>{
        const [label,field]=input(axis+' offset (mm)','number',{min:-10000,max:10000,step:0.01,value:0,required:true});
        offsets.append(label);
        return field;
    });
    offsets.hidden=true;
    placement.onchange=()=>{offsets.hidden=placement.value!=='translate';};
    form.append(placementLabel,offsets,node('button','Save positioned version'));
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before positioning this model.');
        const [x_mm,y_mm,z_mm]=fields.map(field=>Number(field.value));
        const coordinates=placement.value==='translate'?{x_mm,y_mm,z_mm}:{};
        await api(path(project.id,'/versions/'+version.id+'/position'),{method:'POST',
            body:{revision:project.revision,placement:placement.value,...coordinates}});
        await refresh();
        show('Positioned version awaiting review.');
    });
    panel.append(form);
    return panel;
}

function manufacturingOptionsForm(project,version){
    const saved=version.manufacturing_options;
    if(!saved&&!productionProfiles.length)return null;
    const panel=node('details');
    panel.dataset.manufacturingOptionsVersion=version.id;
    panel.append(node('summary','Manufacturing material, colors and finish'));
    const form=node('form');
    const [profileBox,profile]=input('Material and technology','select',{required:true});
    profile.add(new Option('Choose a manufacturing profile',''));
    for(const item of productionProfiles)profile.add(new Option(item.material+' / '+item.technology,item.id));
    const description=node('p');
    const colors=node('fieldset');
    const [finishBox,finish]=input('Manufacturing finish','select',{required:true});
    const save=node('button','Save manufacturing options');
    const sync=()=>{
        const selected=productionProfiles.find(option=>option.id===profile.value);
        description.textContent=selected?.specification??'';
        colors.replaceChildren(node('legend','Available colors'));
        finish.replaceChildren();
        if(selected){
            for(const item of selected.colors){
                const [label,field]=input(item.label,'checkbox',{name:'color',value:item.id,
                    checked:Boolean(saved?.profile===selected.id&&saved.colors.some(color=>color.id===item.id))});
                const swatch=node('span');
                swatch.setAttribute('aria-hidden','true');
                swatch.className='production-swatch';
                swatch.style.backgroundColor=item.hex;
                label.prepend(swatch);
                colors.append(label);
            }
            for(const item of selected.finishes)finish.add(new Option(item.label,item.label));
            if(saved?.profile===selected.id&&selected.finishes.some(item=>item.label===saved.finish.label))
                finish.value=saved.finish.label;
        }
        colors.hidden=finishBox.hidden=!selected;
        save.disabled=!selected;
    };
    if(saved)profile.value=saved.profile;
    profile.onchange=sync;
    sync();
    form.append(profileBox,description,colors,finishBox,save);
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before setting manufacturing options.');
        const selected=productionProfiles.find(item=>item.id===profile.value);
        const chosen=new FormData(form).getAll('color');
        if(!selected||!chosen.length||chosen.length>selected.max_colors)
            throw new Error('Select up to '+(selected?.max_colors??1)+' available colors.');
        await api(path(project.id,'/manufacturing-options'),{method:'POST',body:{
            revision:project.revision,version:version.id,profile:profile.value,colors:chosen,finish:finish.value
        }});
        await refresh();
        show('Manufacturing options saved for this version.');
    });
    if(saved){
        panel.append(node('p',[saved.material,saved.technology,saved.colors.map(color=>color.label).join(', '),saved.finish.label].join(' · ')));
        panel.append(button('Clear manufacturing options',async()=>{
            await api(path(project.id,'/versions/'+version.id+'/manufacturing-options'),{method:'DELETE',body:{revision:project.revision}});
            await refresh();
            show('Manufacturing options cleared.');
        }));
    }
    if(productionProfiles.length)panel.append(form);
    return panel;
}

function affineEditForm(project,version){
    const panel=node('details');
    panel.dataset.affineVersion=version.id;
    panel.append(node('summary','Mirror, duplicate or set units'));
    const form=node('form');
    const [operationLabel,operation]=input('Operation','select');
    operation.add(new Option('Mirror across a coordinate plane','mirror'));
    if(version.geometry?.coordinate_units==='mm'){
        if(version.geometry.solid_volume&&version.geometry.triangles<=4000){
            operation.add(new Option('Duplicate with a gap','duplicate'));
            operation.add(new Option('Extract a disconnected component','extract_component'));
        }
    }else{
        operation.add(new Option('Convert the source units to millimetres','convert_units'));
    }
    const [axisLabel,axis]=input('Axis','select');
    for(const name of ['X','Y','Z'])axis.add(new Option(name,name.toLowerCase()));
    const [gapLabel,gap]=input('Gap between models (mm)','number',{min:1,max:1000,step:0.1,value:5,required:true});
    const [componentLabel,component]=input('Component number, ordered by position','number',
        {min:1,max:16,value:1,step:1,required:true});
    const [unitLabel,unit]=input('Source unit','select');
    for(const name of ['Millimetre','Centimetre','Metre','Inch','Foot'])unit.add(new Option(name,name.toLowerCase()));
    const sync=()=>{
        gapLabel.hidden=gap.disabled=operation.value!=='duplicate';
        axisLabel.hidden=!['mirror','duplicate'].includes(operation.value);
        unitLabel.hidden=operation.value!=='convert_units';
        componentLabel.hidden=component.disabled=operation.value!=='extract_component';
    };
    operation.onchange=sync;
    sync();
    const endpoint=path(project.id,'/versions/'+version.id+'/transform');
    const values=()=>({revision:project.revision,edit:{operation:operation.value,
        ...(operation.value==='convert_units'?{from:unit.value}:operation.value==='extract_component'?
            {index:Number(component.value)}:{axis:axis.value,
            ...(operation.value==='duplicate'?{gap_mm:Number(gap.value)}:{})})}});
    let reviewed;
    const save=button('Save transformed version',async()=>{
        if(editDirty||!reviewed)throw new Error('Save the specification and preview this edit first.');
        await api(endpoint,{method:'POST',body:reviewed});
        await refresh();
        show('Transformed version awaiting review.');
    });
    const invalidate=()=>{reviewed=undefined;save.disabled=true;};
    invalidate();
    form.oninput=invalidate;
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before editing geometry.');
        invalidate();
        const body=values();
        const response=await fetch(endpoint,{method:'POST',cache:'no-store',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({...body,preview_only:true})});
        if(!response.ok)throw new Error((await response.json()).error);
        const url=URL.createObjectURL(await response.blob());
        try {await preview(url,'Model transform preview. Save to create a version.');}
        finally {URL.revokeObjectURL(url);}
        if(JSON.stringify(body)===JSON.stringify(values())){
            reviewed=body;
            save.disabled=false;
        }
    });
    form.append(operationLabel,axisLabel,gapLabel,unitLabel,componentLabel,node('button','Preview transformation'),save);
    panel.append(form);
    return panel;
}

function solidEditForm(project, version){
    const panel=node('details');
    panel.dataset.solidEditVersion=version.id;
    panel.append(node('summary','Edit solid geometry'));
    const form=node('form');
    const [operationLabel,operation]=input('Operation','select');
    operation.replaceChildren(new Option('Add material','union'),new Option('Cut or drill','subtract'),
        new Option('Keep intersection','intersect'));
    const [shapeLabel,shape]=input('Tool','select');
    shape.replaceChildren(new Option('Box','box'),new Option('Cylinder (local Z axis)','cylinder'));
    const candidates=project.versions.filter(item=>item.id!==version.id&&item.review?.decision==='approved'
        &&item.geometry?.coordinate_units==='mm'&&item.geometry?.solid_volume&&item.geometry?.triangles<=4000);
    const [operandLabel,operand]=input('Second model version','select');
    if(candidates.length){
        shape.add(new Option('Another approved model version','version'));
        operand.replaceChildren(...candidates.map(item=>new Option(versionLabel(project,item),item.id)));
    }
    const vector=(title, labels, value, min, max)=>{
        const group=node('fieldset');
        group.append(node('legend',title));
        const fields=labels.map(label=>{
            const [wrapper,field]=input(label,'number',{min,max,value,step:'any',required:true});
            group.append(wrapper);
            return field;
        });
        return [group,()=>fields.map(field=>Number(field.value))];
    };
    const [box,size]=vector('Box dimensions (mm)',['X','Y','Z'],10,1,1000);
    const [cylinder,cylinderSize]=vector('Cylinder dimensions (mm)',['Diameter','Height'],10,1,1000);
    const [position,center]=vector('Tool centre (mm)',['X','Y','Z'],0,-10000,10000);
    const [rotation,angles]=vector('Tool rotation (degrees)',['X','Y','Z'],0,-360,360);
    const syncShape=()=>{
        box.hidden=box.disabled=shape.value!=='box';
        cylinder.hidden=cylinder.disabled=shape.value!=='cylinder';
        operandLabel.hidden=shape.value!=='version';
        position.querySelector('legend').textContent=shape.value==='version'?'Second model offset (mm)':'Tool centre (mm)';
    };
    shape.onchange=syncShape;
    syncShape();
    const endpoint=path(project.id,'/versions/'+version.id+'/solid-edit');
    const values=()=>{
        const [diameter_mm,height_mm]=cylinderSize();
        return {revision:project.revision,edit:{operation:operation.value,center_mm:center(),
            rotation_deg:angles(),tool:shape.value==='box'?{shape:'box',size_mm:size()}:
                shape.value==='version'?{shape:'version',version:operand.value}:
                    {shape:'cylinder',diameter_mm,height_mm}}};
    };
    let reviewed;
    const save=button('Save solid edit as new version',async()=>{
        if(editDirty || !reviewed)throw new Error('Save the project specification and preview this edit first.');
        await api(endpoint,{method:'POST',body:reviewed});
        await refresh();
        show('Solid edit version awaiting review.');
    });
    save.disabled=true;
    form.oninput=()=>{save.disabled=true;reviewed=undefined;};
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before editing geometry.');
        save.disabled=true;
        reviewed=undefined;
        const body=values();
        const response=await fetch(endpoint,{method:'POST',cache:'no-store',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({...body,preview_only:true})});
        if(!response.ok)throw new Error((await response.json()).error);
        const url=URL.createObjectURL(await response.blob());
        try {await preview(url,'Solid edit preview. Save to create a version.');}
        finally {URL.revokeObjectURL(url);}
        if(JSON.stringify(body)===JSON.stringify(values())){
            reviewed=body;
            save.disabled=false;
        }
    });
    form.append(operationLabel,shapeLabel,box,cylinder,operandLabel,position,rotation,node('button','Preview solid edit'),save);
    panel.append(form);
    return panel;
}

function hollowForm(project,version){
    const panel=node('details');
    panel.dataset.hollowVersion=version.id;
    const form=node('form');
    const [shellLabel,thickness]=input('Shell thickness (mm)','number',{
        min:1.2,max:20,step:0.1,value:2,required:true
    });
    const [openingLabel,opening]=input('Base opening diameter (mm)','number',{
        min:2,max:40,step:0.1,value:6,required:true
    });
    const endpoint=path(project.id,'/versions/'+version.id+'/hollow');
    const values=()=>({revision:project.revision,shell:{
        thickness_mm:thickness.valueAsNumber,opening_diameter_mm:opening.valueAsNumber
    }});
    let reviewed;
    const save=button('Save shell as new version',async()=>{
        if(editDirty||!reviewed)throw new Error('Save the project specification and preview the shell first.');
        await api(endpoint,{method:'POST',body:reviewed});
        await refresh();
        show('Shell version awaiting manufacturing review.');
    });
    save.disabled=true;
    form.oninput=()=>{save.disabled=true;reviewed=undefined;};
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before editing geometry.');
        save.disabled=true;
        reviewed=undefined;
        const body=values();
        const response=await fetch(endpoint,{method:'POST',cache:'no-store',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({...body,preview_only:true})});
        if(!response.ok)throw new Error((await response.json()).error);
        const url=URL.createObjectURL(await response.blob());
        try{await preview(url,'Shell preview with a base opening. Save to create a version.');}
        finally{URL.revokeObjectURL(url);}
        if(JSON.stringify(body)===JSON.stringify(values())){
            reviewed=body;
            save.disabled=false;
        }
    });
    form.append(shellLabel,openingLabel,node('button','Preview shell'),save);
    panel.append(node('summary','Hollow a rectangular solid'),form);
    if(config.professional){
        panel.append(button('Request professional hollowing',async()=>{
            if(!form.reportValidity())return;
            if(editDirty)throw new Error('Save the project specification before requesting professional design.');
            await api(path(project.id,'/services'),{method:'POST',body:{kind:'professional',source_version:version.id,
                instructions:`Hollow this model with a ${thickness.value} mm shell and a ${opening.value} mm opening. Review access and drainage for the intended manufacturing process.`}});
            await refresh();
            show('Professional hollowing request submitted.');
        }));
    }
    return panel;
}

function drawLogoContours(canvas, rings){
    const coordinates=rings.flat();
    const xs=coordinates.map(([x])=>x), ys=coordinates.map(([,y])=>y);
    const left=Math.min(...xs), right=Math.max(...xs), bottom=Math.min(...ys), top=Math.max(...ys);
    const scale=244/Math.max(right-left,top-bottom);
    canvas.width=Math.ceil((right-left)*scale+12);
    canvas.height=Math.ceil((top-bottom)*scale+12);
    const context=canvas.getContext('2d');
    context.fillStyle='#fff';
    context.fillRect(0,0,canvas.width,canvas.height);
    context.beginPath();
    for(const ring of rings){
        ring.forEach(([x,y],index)=>context[index===0?'moveTo':'lineTo'](6+(x-left)*scale,6+(top-y)*scale));
        context.closePath();
    }
    context.fillStyle='#0f172a';
    context.fill('evenodd');
    canvas.hidden=false;
}

function printableReliefForm(project, version, logo=false){
    const panel=node('details');
    if(logo)panel.dataset.printableLogoVersion=version.id;
    else panel.dataset.printableVersion=version.id;
    const subject=logo?'logo':'text';
    panel.append(node('summary','Printable '+subject));
    const form=node('form');
    const [textLabel,text]=input('Text (A–Z, 0–9, spaces and hyphens)','text',{required:true,maxLength:16});
    const [fileLabel,file]=input('Logo image','file',{required:true,accept:'image/png,image/jpeg'});
    const [rightsLabel,rights]=input('I have permission to use this artwork','checkbox',{required:true});
    const [rotationLabel,rotation]=input('Logo rotation','select');
    rotation.replaceChildren(...[0,90,180,270].map((n,i)=>new Option(n+'°',i)));
    const [reliefLabel,relief]=input('Relief','select');
    relief.replaceChildren(new Option('Raised dots','raised'),new Option('Engraved dots','recessed'));
    const [sizeLabel,size]=input('Dot pitch (mm)','number',{min:2,max:15,step:0.1,value:2,required:true});
    const [depthLabel,depth]=input('Relief depth (mm)','number',{min:0.6,max:5,step:0.1,value:1,required:true});
    const [xLabel,x]=input('Width offset from centre (mm)','number',{step:0.1,value:0,required:true});
    const [zLabel,z]=input('Depth offset from centre (mm)','number',{step:0.1,value:0,required:true});
    const versionPath=path(project.id,'/versions/'+version.id);
    const [fontLabel,font]=input('Typeface','select');
    font.add(new Option('Dot matrix',''));
    const [fontTextLabel,fontText]=input('Text (up to 3 lines)','textarea',{maxLength:32,required:true,rows:3});
    const [fontSizeLabel,fontSize]=input('Font size (mm)','number',{min:4,max:40,step:0.1,value:12,required:true});
    const [spacingLabel,spacing]=input('Character spacing (mm)','number',{min:0,max:8,step:0.1,value:0,required:true});
    const [alignmentLabel,alignment]=input('Text alignment','select');
    alignment.replaceChildren(new Option('Left','left'),new Option('Centre','center'),new Option('Right','right'));
    const vectorFields=[[fontTextLabel,fontText],[fontSizeLabel,fontSize],[spacingLabel,spacing],[alignmentLabel,alignment]];
    const [logoModeLabel,logoMode]=input('Logo conversion','select');
    logoMode.replaceChildren(new Option('Dot relief (PNG)','dots'),new Option('Trace contours (SVG, PNG, JPEG)','contours'));
    const [logoSizeLabel,logoSize]=input('Longest side (mm)','number',{min:4,max:180,step:0.1,value:16,required:true});
    const [thresholdLabel,threshold]=input('Image threshold (0–255)','number',{min:0,max:255,step:1,value:128,required:true});
    const [invertLabel,invert]=input('Trace light areas instead of dark','checkbox');
    const [noiseLabel,noise]=input('Remove raster specks below this pixel count','number',{
        min:0,max:512,step:1,value:0
    });
    const [simplifyLabel,simplify]=input('Outline simplification (mm)','number',{
        min:0,max:0.5,step:0.005,value:0.025
    });
    const [minFeatureLabel,minFeature]=input('Filter features narrower than (mm)','number',{
        min:0,max:3,step:0.05,value:0
    });
    const [componentLabel,component]=input('Component (blank for all, numbered left to right)','number',{
        min:1,max:64,step:1
    });
    const outlineStatus=node('p');
    outlineStatus.setAttribute('aria-live','polite');
    const contourCanvas=node('canvas');
    contourCanvas.setAttribute('aria-label','Extracted logo contours');
    contourCanvas.hidden=true;
    const traced=()=>logo&&logoMode.value==='contours';
    const endpoint=()=>versionPath+(traced()?'/personalize-contours':logo?'/personalize-logo':
        font.value?'/personalize-font':'/personalize');
    const artworkFormat=()=>{
        const type=file.files[0]?.type;
        if(type==='image/svg+xml'||file.files[0]?.name.toLowerCase().endsWith('.svg'))return 'svg';
        return type==='image/jpeg'||/\.jpe?g$/i.test(file.files[0]?.name??'')?'jpeg':'png';
    };
    const contourValues=()=>({format:artworkFormat(),rights_confirmed:rights.checked,
        threshold:Number(threshold.value),invert:artworkFormat()!=='svg'&&invert.checked,size_mm:Number(logoSize.value),
        noise_pixels:artworkFormat()==='svg'?0:Number(noise.value),simplify_mm:Number(simplify.value),
        minimum_feature_mm:Number(minFeature.value),component:component.value?Number(component.value):null});
    const encodedArtwork=async artwork=>{
        if(!artwork || artwork.size>256*1024)throw new Error('Choose an SVG, PNG or JPEG under 256 KiB.');
        const bytes=new Uint8Array(await artwork.arrayBuffer());
        let binary='';
        for(let offset=0;offset<bytes.length;offset+=8192)binary+=String.fromCharCode(...bytes.subarray(offset,offset+8192));
        return btoa(binary);
    };
    const extract=button('Preview extracted contours',async()=>{
        if(!file.reportValidity()||!rights.reportValidity()||!logoSize.reportValidity()||[threshold,noise,simplify,minFeature,component].some(field=>!field.reportValidity()))return;
        const image=file.files[0], settings=contourValues();
        const result=await api(root+'/logo-contours',{method:'POST',body:{...settings,file_base64:await encodedArtwork(image)}});
        if(image===file.files[0]&&traced()&&JSON.stringify(settings)===JSON.stringify(contourValues())){
            drawLogoContours(contourCanvas,result.contours);
            outlineStatus.textContent=result.component_count+' printable outline component'+(result.component_count===1?'':'s');
        }
    });
    const [surfaceLabel,surfaceMode]=input('Placement','select');
    surfaceMode.add(new Option('Rectangular solid top','rectangular'));
    const supportsSurface=version.geometry?.coordinate_units==='mm' && version.geometry?.solid_volume &&
        version.geometry?.triangles<=4000;
    if(supportsSurface)surfaceMode.add(new Option('Pick a face or supported cylinder side','surface'));
    if(!logo&&supportsSurface)for(const item of printFonts)font.add(new Option(item.label,item.id));
    fontLabel.hidden=font.options.length===1;
    logoModeLabel.hidden=!supportsSurface;
    const [angleLabel,angle]=input(subject+' rotation (degrees)','number',
        {min:-360,max:360,step:'any',value:0,required:true});
    const selection=node('p');
    selection.setAttribute('aria-live','polite');
    let surface;
    const pick=button('Open model to pick a surface',async()=>{
        const viewer=await preview(path(project.id,'/files/'+version.file_id),
            'Click or tap a flat face or supported cylinder side to position the '+subject+'. Drag to rotate.',version.id);
        if(!viewer)return;
        $('viewer').scrollIntoView({block:'center',behavior:'instant'});
        viewer.pickSurface((point_mm,outward_normal)=>{
            surface={point_mm,outward_normal};
            selection.textContent='Placement point (mm) '+point_mm.map(value=>value.toFixed(2)).join(', ');
            invalidate();
            panel.scrollIntoView({block:'nearest'});
        });
    });
    const syncPlacement=()=>{
        const outline=Boolean(font.value);
        const vector=traced();
        if(outline||vector)surfaceMode.value='surface';
        surfaceLabel.hidden=!supportsSurface||outline||vector;
        file.accept=vector?'image/svg+xml,image/png,image/jpeg,.svg':'image/png,image/jpeg';
        rotationLabel.hidden=vector;
        logoSizeLabel.hidden=logoSize.disabled=!vector;
        extract.hidden=!vector;
        thresholdLabel.hidden=threshold.disabled=invertLabel.hidden=!vector||artworkFormat()==='svg';
        noiseLabel.hidden=noise.disabled=!vector||artworkFormat()==='svg';
        simplifyLabel.hidden=simplify.disabled=minFeatureLabel.hidden=minFeature.disabled=
            componentLabel.hidden=component.disabled=outlineStatus.hidden=!vector;
        if(!vector)contourCanvas.hidden=true;
        for(const [label,field] of vectorFields)label.hidden=field.disabled=!outline;
        textLabel.hidden=text.disabled=outline;
        sizeLabel.hidden=size.disabled=outline||vector;
        relief.options[0].text=outline?'Raised lettering':vector?'Raised contours':'Raised dots';
        relief.options[1].text=outline?'Engraved lettering':vector?'Engraved contours':'Engraved dots';
        const picked=surfaceMode.value==='surface';
        xLabel.hidden=zLabel.hidden=picked;
        angleLabel.hidden=selection.hidden=pick.hidden=!picked;
        angle.disabled=!picked;
    };
    surfaceMode.onchange=font.onchange=logoMode.onchange=file.onchange=syncPlacement;
    syncPlacement();
    const values=()=>{
        const selected=surfaceMode.value==='surface'&&surface
            ?{...surface,rotation_deg:Number(angle.value)}:undefined;
        if(traced())return {revision:project.revision,edit:{artwork:contourValues(),
            raised:relief.value==='raised',depth_mm:Number(depth.value),surface:selected}};
        if(font.value)return {revision:project.revision,text:{font:font.value,content:fontText.value,
            size_mm:Number(fontSize.value),spacing_mm:Number(spacing.value),alignment:alignment.value,
            raised:relief.value==='raised',depth_mm:Number(depth.value),surface:selected}};
        return {revision:project.revision,relief:relief.value,pixel_pitch_mm:Number(size.value),
            depth_mm:Number(depth.value),offset_x_mm:Number(x.value),offset_z_mm:Number(z.value),
            surface:selected,
            ...(logo?{quarter_turns:Number(rotation.value),rights_confirmed:rights.checked}:{text:text.value})};
    };
    let reviewed;
    const save=button('Save printable version',async()=>{
        if(editDirty)throw new Error('Save the project specification before editing geometry.');
        if(!reviewed)throw new Error('Preview the current placement before saving.');
        await api(reviewed.endpoint,{method:'POST',body:reviewed.body});
        await refresh();
        show('Printable '+subject+' version created for review.');
    });
    const invalidate=()=>{save.disabled=true;reviewed=undefined;};
    invalidate();
    form.oninput=()=>{
        if(traced()){contourCanvas.hidden=true;outlineStatus.textContent='';}
        invalidate();
        contourCanvas.hidden=true;
    };
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before editing geometry.');
        save.disabled=true;
        if(surfaceMode.value==='surface'&&!surface)throw new Error('Pick a flat face or supported cylinder side before previewing.');
        const placement=values();
        const artwork=file.files[0];
        const previewEndpoint=endpoint();
        let body=placement;
        if(traced()){
            const artworkData={...placement.edit.artwork,file_base64:await encodedArtwork(artwork)};
            body={...placement,edit:{...placement.edit,artwork:artworkData}};
        }else if(logo){
            if(!artwork || artwork.size>18_000)throw new Error('Use a monochrome PNG under 18 KB for dot relief.');
            body={...placement,png_base64:await encodedArtwork(artwork)};
        }
        const response=await fetch(previewEndpoint,{method:'POST',cache:'no-store',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({...body,preview_only:true})});
        if(!response.ok)throw new Error((await response.json()).error);
        const url=URL.createObjectURL(await response.blob());
        try {await preview(url,'Printable '+subject+' geometry preview. Save to create a version.');}
        finally {URL.revokeObjectURL(url);}
        if(previewEndpoint===endpoint() && JSON.stringify(placement)===JSON.stringify(values()) && artwork===file.files[0]){
            reviewed={endpoint:previewEndpoint,body};
            save.disabled=false;
        }
    });
    form.append(...(logo?[logoModeLabel,fileLabel,rightsLabel,rotationLabel,logoSizeLabel,
        thresholdLabel,invertLabel,noiseLabel,simplifyLabel,minFeatureLabel,componentLabel,extract,outlineStatus,contourCanvas]:
        [fontLabel,textLabel,...vectorFields.map(([label])=>label)]),reliefLabel,sizeLabel,depthLabel,
        surfaceLabel,xLabel,zLabel,angleLabel,pick,selection,
        node('button','Preview printable '+subject),save);
    panel.append(node('p',logo?'Use black artwork on a white or transparent PNG up to 24 × 24 pixels.':'Choose a supported surface on an approved model measured in millimetres, then preview the printable text.'),form);
    if(config.professional)panel.append(button('Request professional design for this placement',async()=>{
        if(!form.reportValidity())return;
        if(editDirty)throw new Error('Save the project specification before requesting professional design.');
        let reference_id;
        if(logo&&artworkFormat()!=='svg'){
            const artwork=file.files[0];
            const extension=artwork.type==='image/png'?'png':'jpg';
            const reference=await api(path(project.id,'/files'),{method:'PUT',file:new File([artwork],'Logo reference.'+extension,{type:artwork.type})});
            reference_id=reference.id;
        }
        const artwork=logo?(traced()?'traced '+artworkFormat().toUpperCase()+' logo':'logo with '+rotation.value+' quarter turns'):
            font.value?'text in '+font.selectedOptions[0].textContent+': '+fontText.value:'text: '+text.value;
        const sizing=font.value?`Font size ${fontSize.value} mm, spacing ${spacing.value} mm, aligned ${alignment.value}.`:
            traced()?`Longest side ${logoSize.value} mm. Threshold ${threshold.value}.`:`Dot pitch ${size.value} mm.`;
        const position=surfaceMode.value==='surface'
            ?(surface?`Selected point ${surface.point_mm.map(v=>v.toFixed(3)).join(', ')} mm, outward normal ${surface.outward_normal.map(v=>v.toFixed(4)).join(', ')}, rotation ${angle.value} degrees.`:'Select a suitable face.')
            :`Width offset ${x.value} mm, depth offset ${z.value} mm.`;
        await api(path(project.id,'/services'),{method:'POST',body:{kind:'professional',source_version:version.id,reference_id,
            instructions:`Printable ${relief.value} ${artwork}. ${sizing} Depth ${depth.value} mm. ${position}`}});
        await refresh();
        show('Professional design request submitted.');
    }));
    return panel;
}

function versionLabel(project,version){
    const number=project.versions.length-project.versions.indexOf(version);
    const suffix=version.id===project.active_version?' (current)':'';
    return (version.display_name||'Version '+number)+suffix;
}
function comparisonMetrics(base,target){
    const table=node('table');
    table.append(node('caption','Geometry comparison'));
    const header=node('tr');
    for(const title of ['Measurement','Baseline','Selected','Change']){
        const cell=node('th',title);cell.scope='col';header.append(cell);
    }
    const head=node('thead');head.append(header);table.append(head);
    const body=node('tbody');
    const format=new Intl.NumberFormat(undefined,{maximumSignificantDigits:5});
    const number=(geometry,value,exponent=0)=>Number.isFinite(value)
        ?format.format(value)+(exponent?' '+geometry.coordinate_units+(exponent===2?'²':exponent===3?'³':''):'')
        :'Unavailable';
    const difference=(a,b)=>a===b?'0':(b>a?'+':'')+format.format(b-a);
    const metrics=[
        ['Width',g=>g?.dimensions?.[0],1],['Height',g=>g?.dimensions?.[1],1],['Depth',g=>g?.dimensions?.[2],1],
        ['Triangles',g=>g?.triangles,0],['Surface area',g=>g?.surface_area,2],['Estimated volume',g=>g?.solid_volume,3],
        ['Boundary edges',g=>g?.integrity?.boundary_edges,0],['Non-manifold edges',g=>g?.integrity?.non_manifold_edges,0],
        ['Winding errors',g=>g?.integrity?.inconsistent_edges,0],['Degenerate triangles',g=>g?.integrity?.degenerate_triangles,0],
    ];
    for(const [label,get,exponent] of metrics){
        const a=get(base),b=get(target);
        const row=node('tr');
        const cell=node('th',label);cell.scope='row';
        const comparable=Number.isFinite(a)&&Number.isFinite(b)&&(!exponent||base.coordinate_units===target.coordinate_units);
        row.append(cell,node('td',number(base,a,exponent)),node('td',number(target,b,exponent)),
            node('td',comparable?difference(a,b):'—'));
        body.append(row);
    }
    table.append(body);
    const panel=node('div',undefined,'comparison-metrics');panel.append(table);return panel;
}
async function compareVersions(project,baseline,selected,revisionPreviews){
    clearViewer();
    const activeProject=current;
    if(!baseline||activeProject?.id!==project.id||[baseline,selected].some(version=>!activeProject.versions.some(v=>v.id===version.id&&(revisionPreviews||v.can_preview))))return;
    const controller=new AbortController();viewing=controller;
    displayedVersions=[baseline.id,selected.id];
    const comparison=$('version-comparison');
    comparison.hidden=false;
    const grid=node('div',undefined,'comparison-grid');
    const views=[baseline,selected].map((version,index)=>{
        const card=node('section');
        card.append(node('h4',(index===0?'Baseline · ':'Selected · ')+versionLabel(project,version)),
            node('p',version.review?.decision??'Awaiting review'));
        const canvas=node('div',undefined,'comparison-viewer');
        card.append(canvas);grid.append(card);
        return canvas;
    });
    comparison.append(grid,comparisonMetrics(baseline.geometry,selected.geometry));
    const tools=$('version-tools');
    const close=button('Close comparison',clearViewer);
    tools.append(close);
    close.focus();
    $('model-status').textContent='Loading model previews…';
    try{
        const {mount}=await import('/shop/model-viewer.js');
        const viewers=await Promise.all(views.map((container,index)=>
            mount(container,revisionPreviews?.[index]??path(project.id,'/files/'+[baseline,selected][index].file_id),controller.signal)));
        if(viewing!==controller)return;
        tools.append(button('Reset both views',()=>viewers.forEach(viewer=>viewer.reset())));
        if(viewers.every(viewer=>viewer.direction)){
            for(const name of ['Front','Right','Top']){
                tools.append(button(name,()=>viewers.forEach(viewer=>viewer.direction(name.toLowerCase()))));
            }
        }
        $('model-status').textContent='Model comparison ready.';
    }catch(error){
        if(viewing===controller&&error.name!=='AbortError'){
            controller.abort();
            grid.remove();
            $('model-status').textContent='Model previews could not be loaded.';
        }
    }
}
function versionMetadataForm(project,version){
    const panel=node('details');
    panel.dataset.versionMetadata=version.id;
    panel.append(node('summary','Edit version details'));
    const form=node('form');
    const [nameLabel,name]=input('Version name','text',{value:version.display_name,maxLength:120});
    const [descriptionLabel,description]=input('Version description','textarea',{
        value:version.description,maxLength:1200,rows:3
    });
    form.append(nameLabel,descriptionLabel,node('button','Save version details'));
    formAction(form,async()=>{
        if(editDirty)throw new Error('Save the project specification before updating version details.');
        await api(path(project.id,'/versions/'+version.id+'/metadata'),{method:'PATCH',body:{
            revision:version.metadata_revision,name:name.value,description:description.value
        }});
        await refresh();
        show('Version details saved.');
    });
    panel.append(form);
    return panel;
}

function versions(project){
    const comparable=project.versions.filter(version=>version.can_preview);
    const rows=project.versions.map(version=>{
        const entry=node('div',undefined,'record');
        const active=version.id===project.active_version;
        const date=new Date(version.created_at).toLocaleString();
        const parent=project.versions.find(candidate=>candidate.id===version.parent_id);
        const source=parent?' · From '+versionLabel(project,parent):'';
        entry.append(node('p',versionLabel(project,version)+' · '+date+(version.review?' · '+version.review.decision:'')+source));
        if(version.operation)entry.append(node('p',processingNames[version.operation]??version.operation.replaceAll('_',' ')));
        if(version.description)entry.append(node('p',version.description));
        if(version.can_preview&&project.state==='draft')entry.append(versionMetadataForm(project,version));
        if(version.geometry)entry.append(...geometryDetails(version.geometry));
        if(version.geometry?.coordinate_units==='mm'&&version.can_preview){
            entry.append(wallThicknessPanel(path(project.id,'/versions/'+version.id+'/wall-thickness')));
        }
        if(version.digital)entry.append(link('Review digital license · '+money(version.digital.price_cents),
            '/studio/digital/?version='+encodeURIComponent(version.id)));
        if(version.review?.note) entry.append(node('p',version.review.note));
        if(version.review?.approved_weight_g)entry.append(node('p','Approved unit weight '+version.review.approved_weight_g+' g'));
        if(version.print_checks?.length){
            const check=node('details');
            check.append(node('summary','Printability reports'));
            const percent=new Intl.NumberFormat(undefined,{style:'percent',maximumSignificantDigits:3});
            for(const report of version.print_checks){
                const label=report.operation==='print_repair'
                    ?(report.status==='completed'?'Repair returned no new model':'Repaired model'):'Print check';
                const lines=[
                    label,
                    report.longest_side_mm+' mm longest side',
                    report.watertight?'Watertight':'Open mesh',
                    report.non_manifold.toLocaleString()+' non-manifold elements',
                    report.thinwall_ratio===null?'Wall thickness unavailable':percent.format(report.thinwall_ratio)+' of surface below 1 mm',
                ];
                check.append(node('p',lines.join(' · ')));
            }
            check.append(node('p','Staff review is required for manufacturing approval.'));
            entry.append(check);
        }
        if(version.can_export){
            const downloads=node('details');
            const physical=version.geometry?.coordinate_units==='mm'&&version.geometry?.closed_edges
                &&version.geometry?.solid_volume&&version.geometry.triangles<=10000;
            const formats=physical?['glb','gltf','stl','obj','3mf']:['glb','gltf'];
            downloads.append(node('summary','Export local model'));
            const list=node('ul');
            for(const format of formats){
                const row=node('li');
                row.append(link('Download '+(format==='gltf'?'embedded glTF':format.toUpperCase()),
                    path(project.id,'/versions/'+version.id+'/export/'+format)));
                list.append(row);
            }
            downloads.append(list);
            entry.append(downloads);
        }
        if(version.conversion_mime)entry.append(link('Download '+(version.conversion_mime==='model/stl'?'STL':'3MF'),
            path(project.id,'/versions/'+version.id+'/conversion')));
        if(version.review?.decision==='approved'&&project.state==='draft'){
            const panel=processingForm(project,version);
            if(panel)entry.append(panel);
            entry.append(orientationForm(project,version),affineEditForm(project,version));
            if(version.geometry?.coordinate_units==='mm'){
                const options=manufacturingOptionsForm(project,version);
                if(options)entry.append(options);
            }
            if(version.geometry?.coordinate_units==='mm' && version.geometry?.solid_volume
                && version.geometry?.triangles<=4000)entry.append(solidEditForm(project,version),hollowForm(project,version));
            if(version.geometry?.coordinate_units==='mm')entry.append(positioningForm(project,version));
            entry.append(printableReliefForm(project,version),printableReliefForm(project,version,true));
        }
        if(version.can_preview) entry.append(button('Preview',async()=>{
            await preview(path(project.id,'/files/'+version.file_id),
                'Visual preview. Review the version status for manufacturing approval.',version.id);
        }));
        if(version.can_preview&&version.geometry&&project.state==='draft') entry.append(button('Duplicate as branch',async()=>{
            if(editDirty)throw new Error('Save the specification before starting a branch.');
            await api(path(project.id,'/versions/'+version.id+'/branch'),{method:'POST',body:{revision:project.revision}});
            await refresh();
            show('Branch created from '+versionLabel(project,version)+'.');
        }));
        if(!active&&project.state==='draft') entry.append(button('Restore specification and version',async()=>{
            await api(path(project.id,'/versions/'+version.id+'/restore'),{method:'POST',body:{revision:project.revision}});
            editDirty=false;await refresh();
        }));
        if(version.can_delete&&project.state==='draft') entry.append(button('Delete version',async()=>{
            if(!confirm('Permanently delete this model version?'))return;
            await api(path(project.id,'/versions/'+version.id),{method:'DELETE'});
            clearViewer();await refresh();
        }));
        if(version.can_preview&&comparable.length>1){
            const [label,select]=input('Compare with','select');
            const candidates=comparable.filter(other=>other.id!==version.id);
            select.replaceChildren(...candidates.map(other=>new Option(versionLabel(project,other),other.id)));
            if(candidates.some(other=>other.id===version.parent_id))select.value=version.parent_id;
            entry.append(label,button('Compare models',()=>compareVersions(project,candidates.find(other=>other.id===select.value),version)));
        }
        if(active&&version.can_preview) entry.append(button('Estimate production',async()=>{
            const estimate=await api(path(project.id,'/versions/'+version.id+'/estimate'));
            const parts=[money(estimate.total_cents)+' estimated total'];
            if(estimate.basis==='operational_slicer')parts.push('Based on a compatible slicer profile');
            if(estimate.print_minutes!==undefined)parts.push(estimate.print_minutes+' minutes per item');
            if(estimate.estimated_weight_g!==undefined)parts.push((estimate.weight_basis==='staff_approved'?'Staff-approved weight estimate ':'About ')+estimate.estimated_weight_g+' g per item');
            if(estimate.material_consumption_g!==undefined)parts.push(estimate.material_consumption_g+' g estimated material per item');
            if(estimate.option_premium_cents>0)parts.push(money(estimate.option_premium_cents)+' manufacturing options');
            $('model-status').textContent=parts.join(' · ');
        }));
        if(active&&version.review?.decision==='approved'&&project.state==='draft')entry.append(button('Create scaled version',async()=>{
            const {width_mm,height_mm,depth_mm}=collectSpec();
            if(!width_mm||!height_mm||!depth_mm)throw new Error('Enter width, height and depth in the specification first.');
            await api(path(project.id,'/versions/'+version.id+'/resize'),{method:'POST',body:{width_mm,height_mm,depth_mm}});
            editDirty=false;await refresh();
        }));
        return entry;
    });
    if(project.catalog?.has_preview&&project.catalog_product){
        rows.unshift(button('Preview original Shop model',()=>preview('/api/catalog/previews/'+project.catalog_product,
            'Original Shop model. Preview only.')));
    }
    $('versions').replaceChildren(...(rows.length?rows:[node('p','No model versions yet.')]));
}
function professionalRevisions(request,project){
    const panel=node('details');
    panel.dataset.professionalRevisions=request.id;
    panel.append(node('summary','Professional design revisions'));
    const content=node('div');
    panel.append(content);
    const endpoint=root+'/services/'+request.id;
    const load=async()=>{
        const {revisions,completion,allowance,digital_conversion}=await api(endpoint+'/design-revisions');
        const rows=[];
        rows.push(node('p',allowance.balance.remaining+' additional revisions available'));
        for(const quote of allowance.additional_quotes){
            const item=node('article');
            item.append(node('p',quote.units+' additional revisions ? '+money(quote.amount_cents)),node('p',quote.note));
            item.append(button('Download revision quotation PDF',async()=>{
                const documents=root+'/quotes/'+quote.id+'/documents';
                const {id}=await api(documents,{method:'POST'});
                location.assign(documents+'/'+id);
            }));
            if(!quote.decision&&new Date(quote.expires_at)>new Date()&&!completion){
                for(const [label,decision] of [['Accept quotation','accepted'],['Decline quotation','declined']]){
                    item.append(button(label,async()=>{
                        await api(endpoint+'/revision-quotes/'+quote.id+'/decision',{method:'POST',body:{decision}});
                        await load();
                    }));
                }
            }
            if(quote.decision==='accepted'){
                item.append(link('Review revision payment','/studio/design-payment/?quote='+encodeURIComponent(quote.id)));
            }
            if(quote.decision&&quote.decision!=='accepted')item.append(node('p','Quotation '+quote.decision));
            rows.push(item);
        }
        if(completion){
            rows.push(node('p','Final design complete.'));
            if(completion.manufacturing_request)rows.push(node('p','Manufacturing request created.'));
            else rows.push(button('Request manufacturing for final design',async()=>{
                await api(endpoint+'/design-manufacturing',{method:'POST'});
                await refresh();
                show('Manufacturing requested for the approved final design.');
            }));
            if(digital_conversion?.approved_at){
                rows.push(link('Review private digital license','/studio/digital/?version='+encodeURIComponent(completion.version)));
            }else if(digital_conversion){
                rows.push(node('p','Your digital license request is awaiting staff review.'));
            }else{
                const license=node('form');
                const [rightsLabel,rights]=input('I have permission to authorize private digital delivery of this design','checkbox',{required:true});
                const submit=node('button','Request a private digital license');
                submit.type='submit';
                license.append(rightsLabel,submit);
                formAction(license,async()=>{
                    await api(endpoint+'/design-digital',{method:'POST',body:{rights_confirmed:rights.checked}});
                    await load();
                });
                rows.push(license);
            }
        }
        for(const [index,revision] of revisions.entries()){
            const row=node('article');
            const name=revision.final_candidate?'Final design candidate':'Revision '+revision.number;
            row.append(node('h4',name),node('p',revision.note),button('Preview '+name.toLowerCase(),async()=>{
                await preview(endpoint+'/design-revisions/'+revision.id+'/preview','Private professional design preview.');
                $('viewer').scrollIntoView({block:'center',behavior:'instant'});
            }));
            const prior=revisions[index+1];
            const baseline=project.versions.find(item=>item.id===prior?.version_id);
            const selected=project.versions.find(item=>item.id===revision.version_id);
            if(baseline&&selected&&baseline.id!==selected.id){
                row.append(button('Compare with previous revision',async()=>{
                    const urls=[prior,revision].map(item=>endpoint+'/design-revisions/'+item.id+'/preview');
                    await compareVersions(project,baseline,selected,urls);
                    $('viewer').scrollIntoView({block:'center',behavior:'instant'});
                }));
            }
            if(revision.decision){
                row.append(node('p',revision.decision==='approved'?'Approved by you':revision.decision==='rejected'?'Rejected by you':'Changes requested'));
                if(revision.feedback)row.append(node('p',revision.feedback));
            }else if(index===0&&!completion){
                const form=node('form');
                const [label,feedback]=input('Revision feedback','textarea',{maxLength:1200,rows:3});
                const approve=node('button',revision.final_candidate?'Approve final design':'Approve revision');
                approve.value='approved';
                if(revision.final_candidate&&revision.model_review!=='approved'){
                    approve.disabled=true;
                    row.append(node('p','Final approval is available after staff reviews the model.'));
                }
                const change=node('button','Request revision changes');
                change.value='changes';
                const reject=node('button','Reject revision');
                reject.value='rejected';
                form.append(label,approve,change,reject);
                formAction(form,async(_form,event)=>{
                    const decision=event.submitter?.value;
                    if(!decision)return;
                    if(decision!=='approved'&&!feedback.value.trim())throw new Error('Add feedback explaining your decision.');
                    await api(endpoint+'/design-revisions/'+revision.id+'/decision',{method:'POST',body:{
                        decision,feedback:feedback.value
                    }});
                    await load();
                    show(decision==='approved'?'Design decision saved.':'Revision feedback sent.');
                });
                row.append(form);
            }
            rows.push(row);
        }
        content.replaceChildren(...(rows.length?rows:[node('p','The designer has not shared a revision yet.')]));
    };
    panel.addEventListener('toggle',()=>{
        if(panel.open)load().catch(error=>{content.textContent=error.message;});
    });
    return panel;
}

function services(project){
    const actions=[];
    for(const [kind,title] of Object.entries(requestTypes)){
        if ((kind==='professional'&&!config.professional)||(kind==='manufacturing'&&!project.active_version)||project.state!=='draft') continue;
        if(kind==='professional'){
            const panel=node('details');
            panel.append(node('summary',title));
            const form=node('form');
            const [sourceLabel,source]=input('Source model to share','select');
            source.add(new Option('No source model',''));
            for(const version of project.versions.filter(item=>item.can_preview)){
                source.add(new Option(versionLabel(project,version),version.id));
            }
            const [referenceLabel,reference]=input('Reference image to share','select');
            reference.add(new Option('No reference image',''));
            for(const image of project.files.filter(item=>item.kind==='reference')){
                reference.add(new Option(image.name,image.id));
            }
            const [instructionsLabel,instructions]=input('Design instructions','textarea',{maxLength:1000,rows:3});
            const submit=node('button',title);
            submit.type='submit';
            form.append(sourceLabel,referenceLabel,instructionsLabel,submit);
            formAction(form,async()=>{
                await api(path(project.id,'/services'),{method:'POST',body:{
                    kind,source_version:source.value||null,reference_id:reference.value||null,
                    instructions:instructions.value.trim()||null,
                }});
                await refresh();
            });
            panel.append(form);
            actions.push(panel);
        }else{
            actions.push(button(title,async()=>{await api(path(project.id,'/services'),{method:'POST',body:{kind}});await refresh();}));
        }
    }
    $('service-actions').replaceChildren(...actions);
    const rows=project.requests.map(request=>{
        const record=node('div',undefined,'record');
        record.append(node('p',requestTypes[request.kind]+' · '+request.state));
        if(request.kind==='professional')record.append(professionalRevisions(request,project));
        const options=request.manufacturing_options;
        if(options)record.append(node('p',[options.material,options.technology,
            options.colors.map(color=>color.label).join(', '),options.finish.label].join(' · ')));
        const quote=request.quote;
        if(!quote)return record;
        record.append(button('Download quotation PDF', async () => {
            const endpoint = root + '/quotes/' + quote.id + '/documents';
            const { id } = await api(endpoint, { method: 'POST' });
            location.assign(endpoint + '/' + id);
        }));
        record.append(node('p',money(quote.amount_cents)+' · Expires '+new Date(quote.expires_at).toLocaleDateString()),node('p',quote.note));
        if(request.kind==='manufacturing'&&quote.quantity>1)record.append(node('p',quote.quantity+' items'));
        if(request.kind==='manufacturing'&&quote.approved_weight_g)record.append(node('p',quote.approved_weight_g+' g approved per item'));
        if(!quote.decision&&new Date(quote.expires_at)>new Date()){
            for(const [name,decision] of [['Accept','accepted'],['Decline','declined'],['Request changes','changes']]){
                record.append(button(name,async()=>{
                    await api(root+'/quotes/'+quote.id+'/decision',{method:'POST',body:{decision}});await refresh();
                }));
            }
        }
        if(quote.fees){
            const items=node('ul');
            for(const [amount,label] of [
                [quote.fees.consultation_cents,'Consultation'],
                [quote.fees.fixed_cents,'Fixed design fee'],
                [quote.fees.hourly_total_cents,quote.fees.hours+' design hours'],
                [quote.fees.revision_total_cents,quote.fees.revisions+' revisions'],
                [quote.fees.minimum_adjustment_cents,'Minimum fee adjustment'],
            ])if(amount>0)items.append(node('li',label+' '+money(amount)));
            record.append(items);
        }
        if(quote.deposit_cents>0)record.append(node('p','Deposit '+money(quote.deposit_cents)));
        if(quote.decision==='accepted'&&request.kind==='professional'&&quote.amount_cents>0){
            record.append(link('Review design payment','/studio/design-payment/?quote='+encodeURIComponent(quote.id)));
        }
        if(quote.decision==='accepted'&&request.kind==='manufacturing'){
            const [label,code]=input('Promotion codes, separated by commas (optional)','text',{maxLength:168,autocomplete:'off'});
            if(quote.promotion_eligible)record.append(label);
            record.append(link('Review delivery','/shop/delivery/?manufacturing='+encodeURIComponent(quote.id)));
            record.append(button('Review collection order',async()=>{
                const checkout=root+'/quotes/'+quote.id+'/collection';
                const promoCode=code.value.trim();
                const query=promoCode?'?'+new URLSearchParams({promo_code:promoCode}):'';
                const price=await api(checkout+query);
                const discount=price.promotion?.discount_cents
                    ?'Promotion savings '+money(price.promotion.discount_cents)+'. ':'';
                if(!confirm(discount+'Pay '+money(price.total_cents)+' on collection at '+price.location+'?'))return;
                const order=await api(checkout,{method:'POST',body:{
                    revision:price.revision,total_cents:price.total_cents,promo_code:promoCode||null,
                    promotion_version:price.promotion_version,
                }});
                location.assign('/shop/?order='+order.id);
            }));
        }
        return record;
    });
    $('requests').replaceChildren(...rows);
}
function projectOrders(project,fresh){
    const rows=project.orders;
    const panel=$('project-orders');
    if(fresh)panel.open=false;
    $('project-order-count').textContent=rows.length?'('+rows.length+')':'';
    const labels={manufacturing:'Manufacturing',digital:'Digital license',design:'Professional design'};
    const statuses={awaiting_payment:'Awaiting payment',paid:'Paid',fulfilled:'Fulfilled',
        cancelled:'Cancelled',expired:'Expired',refunded:'Refunded'};
    const entries=rows.map(order=>{
        const row=node('div',undefined,'record');
        const title=node('a',labels[order.kind]??'View order');
        title.href='/shop/?order='+encodeURIComponent(order.id);
        const price=new Intl.NumberFormat(undefined,{style:'currency',currency:order.currency}).format(order.total_cents/100);
        row.append(title,node('p',[statuses[order.status]??order.status,price,
            new Date(order.created_at).toLocaleDateString()].join(' ? ')));
        if(order.production){
            const {ordered,completed,shipped,delivered}=order.production;
            row.append(node('p',completed+' of '+ordered+' produced ? '+shipped+' shipped ? '+delivered+' delivered'));
        }
        return row;
    });
    $('project-order-list').replaceChildren(...(entries.length?entries:[node('p','This project has no orders yet.')]));
}
function render(fresh) {
    const project=current;
    $('project-title').textContent=project.title;
    $('assistant-name').textContent=config.assistant_name;
    $('catalog-source').hidden=!project.catalog;
    if(project.catalog){
        $('catalog-source').href='/shop/?product='+encodeURIComponent(project.catalog.slug);
        $('catalog-source').textContent='Original Shop product';
    }
    $('specification').querySelector('button').hidden=project.state!=='draft';
    $('automatic-consent').hidden=config.generation_mode!=='automatic'
        ||!['text','image','multiview'].includes(project.method)||project.state!=='draft';
    $('automatic-image-request').hidden=config.generation_mode!=='automatic'||!project.generation_opt_in
        ||!['image','multiview'].includes(project.method)||project.state!=='draft'||Boolean(project.requests.length)
        ||!config.openai||!config.tripo||!config[project.method];
    if(fresh||$('automatic-image-request').hidden)$('conversation').elements.auto_generate.checked=false;
    $('upload').hidden=project.state!=='draft';
    $('conversation').hidden=project.state!=='draft'||(!config.openai&&!project.requests.length);
    $('send').textContent=project.requests.length?'Send message to staff':'Send to design assistant';
    const generationMethods=['text','image','multiview'];
    const options=generationMethods.filter(name=>config[name]);
    $('generation').hidden=!config.tripo||!config.openai||project.state!=='draft'
        ||!generationMethods.includes(project.method)||!options.length;
    if(fresh){
        $('generation-method').replaceChildren(...options.map(name=>new Option(methods[name],name)));
        if(options.includes(project.method)) $('generation-method').value=project.method;
    }
    projectActions(project);projectOrders(project,fresh);renderMessages(project);files(project,fresh);jobs(project);versions(project);services(project);
    if(fresh)buildViews(project);
}
async function notifications(){
    const rows=await api(root+'/notifications');
    $('notifications').replaceChildren(...rows.map(item=>{
        const row=node('div',undefined,'record');
        row.append(node('p',item.body));
        if(item.project_id)row.append(button('Open project',()=>select(item.project_id,true)));
        if(!item.read_at)row.append(button('Mark read',async()=>{
            await api(root+'/notifications/'+item.id+'/read',{method:'POST'});await notifications();
        }));
        return row;
    }));
}
function newPanel(on) {
    $('create').hidden=!on;
    if(on)$('create').elements.title.focus();
}
$('new-project').onclick=()=>newPanel(true);
$('close-create').onclick=()=>newPanel(false);
$('units').onchange=()=>updateUnits(true);
$('project-filter').onchange=()=>{page=1;list().catch(e=>show(e.message));};
$('project-search').oninput=()=>{clearTimeout(search);search=setTimeout(()=>{page=1;list().catch(e=>show(e.message));},240);};
$('specification').oninput=()=>{editDirty=true;};
$('generation-method').onchange=()=>buildViews(current);
$('generate').oninput=()=>{generateKey=crypto.randomUUID();generationAttempt=undefined;};
$('conversation').oninput=()=>{conversationKey=crypto.randomUUID();};

const launch=new URLSearchParams(location.search);
formAction($('create'),async form=>{
    const data=Object.fromEntries(new FormData(form));
    if(launch.get('product')&&data.method==='catalog'){
        data.product=launch.get('product');data.variant=launch.get('variant');
    }
    const created=await api(root+'/projects',{method:'POST',body:data});
    await list();await select(created.id,true);
});
formAction($('specification'),async form=>{
    await api(path(current.id),{method:'PUT',body:{revision:current.revision,title:form.elements.title.value,specification:collectSpec(),
        generation_opt_in:form.elements.generation_opt_in.checked}});
    editDirty=false;await refresh();await list();show('Specification saved.');
});
formAction($('upload'),async form=>{
    await api(path(current.id,'/files'),{method:'PUT',file:$('file').files[0]});
    form.reset();await refresh();show('Attachment uploaded.');
});
function selectedGenerationReferences(){
    return [...$('views').querySelectorAll('select')].filter(field=>field.value)
        .map(field=>({id:field.value,view:field.name==='reference'?'front':field.name}));
}
formAction($('conversation'),async form=>{
    const text=form.elements.text.value;
    if(current.requests.length)await api(path(current.id,'/message'),{method:'POST',body:{body:text}});
    else {
        if(editDirty)throw new Error('Save your specification before sending a design message.');
        const references=new Set(new FormData(form).getAll('reference'));
        let generation_references;
        if(form.elements.auto_generate.checked&&!$('automatic-image-request').hidden){
            if($('generation-method').value!==current.method)throw new Error('Select the project?s generation method and image views first.');
            generation_references=selectedGenerationReferences();
            const minimum=current.method==='image'?1:2;
            if(generation_references.length<minimum||!generation_references.some(ref=>ref.view==='front')
                ||new Set(generation_references.map(ref=>ref.id)).size!==generation_references.length){
                throw new Error('Choose a front view and the required distinct image views.');
            }
            for(const reference of generation_references)references.add(reference.id);
            if(references.size>4)throw new Error('Include up to four reference images.');
        }
        const result=await api(path(current.id,'/conversation'),{method:'POST',body:{
            id:conversationKey,revision:current.revision,text,references:[...references],generation_references
        }});
        if(result.generation_job)show('Automatic generation queued using one free allowance.');
        else if(result.generation_confirmation_required)show('Review the saved specification and confirm generation when ready.');
    }
    form.elements.text.value='';form.elements.auto_generate.checked=false;conversationKey=crypto.randomUUID();await refresh();
});
formAction($('generate'),async form=>{
    if(editDirty)throw new Error('Save the specification before generating.');
    const operation=form.elements.operation.value;
    const references=selectedGenerationReferences();
    const project=current.id;
    const revision=current.revision;
    const key=generateKey;
    if(generationAttempt?.id!==key||generationAttempt.revision!==revision){
        const repeat=form.elements.repeat.checked;
        const promoCode=form.elements.generation_promo.value.trim();
        const pricingQuery=new URLSearchParams({operation:repeat?'regeneration':operation});
        if(promoCode)pricingQuery.set('promo_code',promoCode);
        const prices=await api(root+'/generation-prices?'+pricingQuery);
        if(current?.id!==project||current.revision!==revision||generateKey!==key)return;
        const authorizedUnits=prices.authorized_units;
        if(authorizedUnits>prices.granted)throw new Error('You do not have enough generation credits for this operation.');
        const saving=prices.discount_units?' The promotion saves '+prices.discount_units+' credits.':'';
        if((authorizedUnits>0||saving)&&!confirm('Use '+authorizedUnits+' generation credits?'+saving))return;
        generationAttempt={id:key,revision,operation,prompt:form.elements.generation_prompt.value,
            references,confirmed:form.elements.confirmed.checked,repeat,authorized_units:authorizedUnits,
            promo_code:promoCode||null,promotion_version:prices.promotion_version};
    }
    try{
        await api(path(project,'/generate'),{method:'POST',body:generationAttempt});
    }catch(error){
        if(generationAttempt?.id===key&&error.status>=400&&error.status<500)generationAttempt=undefined;
        throw error;
    }
    if(current?.id!==project||generateKey!==key)return;
    form.elements.confirmed.checked=false;form.elements.repeat.checked=false;
    form.elements.generation_promo.value='';generateKey=crypto.randomUUID();
    generationAttempt=undefined;
    await refresh();show('Generation queued.');
});
formAction($('notification-preferences'),async form=>{
    await api(root+'/preferences',{method:'POST',body:{completion_email:form.elements.completion_email.checked,
        failure_email:form.elements.failure_email.checked}});
    show('Email preferences saved.');
});
function suggestions(){
    $('suggestions').replaceChildren();
    for(const text of (config.suggested_prompts??'').split(/\r?\n/).map(s=>s.trim()).filter(Boolean).slice(0,6)){
    $('suggestions').append(button(text,()=>{$('prompt').value=text;$('prompt').focus();}));
}
}
async function init(){
    fields();updateUnits(false);
    await Promise.all([refreshOptions(),api(root+'/print-fonts').then(fonts=>{printFonts=fonts;}),
        api(root+'/manufacturing-options').then(profiles=>{productionProfiles=profiles;})]);
    $('workspace').hidden=false;
    $('welcome').textContent=config.welcome;
    $('start-guidance').textContent=config.openai?'Start with a description or reference image.':'You can prepare a project and request human design assistance.';
    const items=Object.entries(methods).filter(([key])=>{
        if(key==='catalog')return config.catalog&&launch.has('product');
        return Boolean(config[key==='upload'?'uploaded_models':key]);
    });
    const options=items.filter(([key])=>!['upload','professional'].includes(key)||(key==='upload'?config.uploaded_models:config.professional));
    $('create').elements.method.replaceChildren(...options.map(([value,label])=>new Option(label,value)));
    $('new-project').hidden=!config.enabled;
    if(launch.has('product')&&config.catalog){
        $('create').elements.method.value='catalog';newPanel(true);
    }
    suggestions();
    const preferences=await api(root+'/preferences');
    for(const [name,value] of Object.entries(preferences))$('notification-preferences').elements[name].checked=value;
    await Promise.all([list(),notifications()]);
    if(launch.has('project'))await select(launch.get('project'));
    poll=setInterval(async()=>{
        if(!current||document.hidden||!current.jobs.some(j=>activeJobs.has(j.status)))return;
        try{await refresh();}catch(error){show(error.message);}
    },6500);
}
window.addEventListener('pagehide',()=>{clearInterval(poll);clearViewer();});
init().catch(error=>show(error.message,true));

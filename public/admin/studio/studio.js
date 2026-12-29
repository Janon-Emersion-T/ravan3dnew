import { $, api, button, formAction, geometryDetails, wallThicknessPanel, input, jobStates, link, methods, modelViewer, money, node, show } from '/studio/ui.js?v=geometry-details';

import { pricingFields } from '/admin/commerce/service-pricing.js';
const root='/api/admin/studio';
const title = name => name.replaceAll('_',' ').replace(/^./,c=>c.toUpperCase());
const micros = n => 'CAD '+(Number(n??0)/1000000).toFixed(4);
const controls=(name,values)=>[name,'select',values];
let configuration, selected, project, viewport, page=1;

function fieldset(form, defs, values={}, submit='Save'){
    const controls=[];
    for(const [name,type,choices] of defs){
        const label=name==='free_lifetime_days'?'Free allowance days after email verification':title(name);
        const [box,field]=input(label,type,{name});
        if(type==='select')for(const value of choices)field.add(new Option(value ? title(value) : 'Use global setting',value));
        if(type==='checkbox')field.checked=Boolean(values[name]);
        else field.value=values[name]??'';
        if(type==='number'){field.step='1';field.min='0';}
        if(name==='free_lifetime_days'){field.min='1';field.max='3650';}
        if(type==='password')field.autocomplete='current-password';
        controls.push(box);
    }
    const submitButton=node('button',submit);submitButton.type='submit';
    form.replaceChildren(...controls,submitButton);
}
function values(form){
    const body={};
    for(const field of form.elements){
        if(!field.name)continue;
        if(field.type==='checkbox')body[field.name]=field.checked;
        else if(field.type==='number')body[field.name]=field.value===''?null:Number(field.value);
        else body[field.name]=field.value===''?null:field.value;
    }
    return body;
}
function quickForm(defs,action,label,pre={}){
    const form=node('form');
    fieldset(form,defs,pre,label);
    formAction(form,async f=>action(values(f),f));
    return form;
}
async function list(){
    const filters=new URLSearchParams(new FormData($('queue-filters')));filters.set('page',page);
    const display=$('queue-status');display.textContent='Loading queue…';
    try{
        const response=await api(root+'/projects?'+filters);
        $('queue').replaceChildren(...response.items.map(item=>{
            const row=node('article',undefined,'row');
            row.append(button(item.title,()=>openProject(item)),node('span',item.email),
                node('span',methods[item.method]??item.method));
            if(item.job)row.append(node('span',jobStates[item.job.status]??item.job.status));
            if(item.request)row.append(node('span',title(item.request.kind)+' · '+item.request.state));
            return row;
        }));
        display.textContent=response.items.length?'':'No projects match.';
        const nav=[];
        if(page>1)nav.push(button('Previous',()=>{page--;return list();}));
        if(response.has_more)nav.push(button('Next',()=>{page++;return list();}));
        $('queue-pages').replaceChildren(...nav);
    }catch(error){display.textContent=error.message;}
}
function clearViewer(){
    viewport?.abort();viewport=undefined;$('viewer').hidden=true;$('viewer').replaceChildren();$('viewer-tools').replaceChildren();
}
async function loadCustomerAllowance(){
    const form=$('allowances');
    const id=form.elements.customer.value.trim();
    if(!id)throw new Error('Enter a customer ID.');
    const result=await api(root+'/customers/'+encodeURIComponent(id));
    if(form.elements.customer.value.trim()!==id)return;
    for(const field of form.elements){
        if(!field.name||field.name==='customer')continue;
        if(field.type==='checkbox')field.checked=Boolean(result[field.name]);
        else field.value=result[field.name]??'';
    }
    form.elements.free_allowance.focus();
}
function copyCustomer(item){
    $('allowances').elements.customer.value=item.user_id;
    $('grants').elements.customer.value=item.user_id;
    $('allowances').closest('details').open=true;
    return loadCustomerAllowance();
}
async function refreshProject(){
    if(selected)await openProject(selected);
    await list();
}
async function openProject(item){
    const id=item.id;
    if(selected?.id!==id)clearViewer();
    selected=item;
    project=await api(root+'/projects/'+id);
    if(selected.id!==id)return;
    $('project').hidden=false;$('project-title').textContent=project.title;
    const area=$('project-detail');
    const actions=node('div',undefined,'row');
    actions.append(button('Use this customer in allowances',()=>copyCustomer(item)));
    actions.append(quickForm([['included','number'],['reason','textarea']],async body=>{
        await api(root+'/customers/'+item.user_id+'/revision-policy',{method:'POST',body});
        show('Revision policy for future requests saved.');
    },'Save customer revision policy (leave allowance blank for the default)'));
    area.replaceChildren(actions,slicerPanel(project));
    if(configuration){
        const budget=node('details');
        budget.append(node('summary','Project assistant token limit'),
            node('p','Leave blank to inherit the Studio limit. Enter zero for an unlimited project.'),
            quickForm([['token_limit','number']],async data=>{
                await api(root+'/projects/'+id+'/assistant-budget',{method:'POST',body:{
                    token_limit:data.token_limit,expected_limit:project.assistant_token_override,
                }});
                show('Project token limit saved.');
                await refreshProject();
            },'Save project token limit',{token_limit:project.assistant_token_override}));
        area.append(budget);
    }
    if(project.catalog)area.append(link('Original Shop product','/shop/?product='+encodeURIComponent(project.catalog.slug)));
    if(project.catalog?.has_preview&&project.catalog_product)area.append(button('Preview original Shop model',async()=>{
        clearViewer();viewport=new AbortController();$('viewer').hidden=false;
        await modelViewer($('viewer'),'/api/catalog/previews/'+project.catalog_product,$('viewer-tools'),viewport.signal);
    }));
    const spec=node('dl');
    for(const [key,value] of Object.entries(project.specification))spec.append(node('dt',title(key)),node('dd',String(value)));
    if(spec.children.length)area.append(spec);
    const attachments=node('div');
    for(const f of project.files)attachments.append(link(f.name,root+'/projects/'+id+'/files/'+f.id),' ');
    area.append(attachments);
    const messages=node('div');
    for(const m of project.messages)messages.append(node('p',title(m.role)+' · '+m.body,'note'));
    area.append(messages,quickForm([['body','textarea']],async data=>{
        await api(root+'/projects/'+id+'/message',{method:'POST',body:data});await refreshProject();
    },'Send customer message'));
    const upload=node('form');
    const [label,file]=input('Design revision GLB, glTF, STL, OBJ or 3MF','file',{accept:'.glb,.gltf,.stl,.obj,.3mf',required:true});
    const submit=node('button','Upload revision');submit.type='submit';
    upload.append(label,submit);area.append(upload);
    formAction(upload,async()=>{
        await api(root+'/projects/'+id+'/files',{method:'PUT',file:file.files[0]});await refreshProject();
    });
    for(const version of project.versions){
        const card=node('article');
        card.append(node('h3','Model '+version.id),node('p',version.review?.decision??'Awaiting review'));
        if(version.display_name)card.append(node('p',version.display_name));
        if(version.operation)card.append(node('p',title(version.operation)));
        if(version.description)card.append(node('p',version.description));
        if(version.geometry)card.append(...geometryDetails(version.geometry));
        if(version.geometry?.coordinate_units==='mm'){
            card.append(wallThicknessPanel(root+'/projects/'+project.id+'/versions/'+version.id+'/wall-thickness',true));
        }
        card.append(button('View private model',async()=>{
            clearViewer();viewport=new AbortController();$('viewer').hidden=false;
            await modelViewer($('viewer'),root+'/projects/'+id+'/files/'+version.file_id,$('viewer-tools'),viewport.signal);
        }));
        if(version.review?.approved_weight_g)card.append(node('p','Approved unit weight '+version.review.approved_weight_g+' g'));
        card.append(quickForm([controls('decision',['approved','changes','rejected']),['approved_weight_g','number'],['note','textarea']],async data=>{
            if(data.decision!=='approved')data.approved_weight_g=null;
            await api(root+'/projects/'+id+'/versions/'+version.id+'/review',{method:'POST',body:data});
            await refreshProject();
        },'Save model review',{approved_weight_g:version.review?.approved_weight_g}));
        const digital=node('details');
        let digitalPricing;
        const digitalForm=quickForm([
            ['enabled','checkbox'],['price_cents','number'],controls('license',['personal','commercial']),
            ['max_downloads','number'],['entitlement_days','number'],['license_terms','textarea'],
        ],async body=>{
            body.pricing=digitalPricing();
            await api(root+'/versions/'+version.id+'/digital',{method:'POST',body});
            show('Digital eligibility saved.');
        },'Save digital policy',version.digital_configuration??{enabled:false,price_cents:0,max_downloads:1,entitlement_days:30});
        digitalPricing=pricingFields(digitalForm);
        digital.append(node('summary','Digital eligibility'),digitalForm);
        const uploadDeliverable=node('form');
        const [deliverableLabel,deliverable]=input('Private licensed GLB','file',{accept:'.glb',required:true});
        const deliverableSubmit=node('button','Upload licensed deliverable');
        deliverableSubmit.type='submit';
        uploadDeliverable.append(deliverableLabel,deliverableSubmit);
        formAction(uploadDeliverable,async()=>{
            await api(root+'/versions/'+version.id+'/digital-deliverable',{method:'PUT',file:deliverable.files[0]});
            show('Private licensed deliverable saved.');
        });
        digital.append(uploadDeliverable);
        const publication=version.public_listing;
        if(version.digital_configuration){
            const listing=quickForm([
                ['title','text'],['description','textarea'],['rights_confirmed','checkbox'],['published','checkbox']
            ],async body=>{
                await api(root+'/versions/'+version.id+'/publication',{method:'POST',body:{
                    ...body,description:body.description??'',revision:publication?.revision??0
                }});
                await refreshProject();
            },'Save public listing',publication??{});
            digital.append(node('h3','Public digital catalog'),node('p','Confirm distribution rights before publishing. Use a public title and description. Replacing the file withdraws the listing.'),listing);
        }
        card.append(digital);area.append(card);
    }
    for(const req of project.requests){
        const block=node('article');block.append(node('h3',title(req.kind)),node('p',req.state));
        if(req.professional_instructions)block.append(node('p',req.professional_instructions));
        if(req.professional_reference_id)block.append(link('Design reference',root+'/projects/'+id+'/files/'+req.professional_reference_id));
        if(req.kind==='professional')block.append(designRevisionPanel(req,project));
        if(req.quote)block.append(node('p',money(req.quote.amount_cents)+' · '+req.quote.note));
        if(req.quote?.assembly_cost!=null)block.append(node('p','Frozen assembly production estimate '+money(req.quote.assembly_cost)));
        if(req.kind==='professional'&&['requested','assigned','changes','quoted','accepted'].includes(req.state))block.append(quickForm([
            ['staff_id','text'],['note','textarea'],
        ],async body=>{await api(root+'/services/'+req.id+'/assign',{method:'POST',body:{...body,note:body.note??'',assignment_token:req.assignment_token}});await refreshProject();},
        'Save designer assignment (leave ID blank to revoke)',{staff_id:req.assigned_to,note:req.private_note}));
        if(['requested','assigned','changes','quoted'].includes(req.state)&&req.kind==='professional'){
            let designPricing;
            const designForm=quickForm([
                ['consultation','checkbox'],['fixed','checkbox'],['hours','number'],['revisions','number'],
                ['deposit_cents','number'],['note','textarea'],['days','number'],
            ],async data=>{
                await api(root+'/services/'+req.id+'/quote',{method:'POST',body:{
                    cents:0,note:data.note,days:data.days,pricing:designPricing(),fees:{
                        consultation:data.consultation,fixed:data.fixed,hours:data.hours??0,
                        revisions:data.revisions??0,deposit_cents:data.deposit_cents??0,
                    },
                }});
                await refreshProject();
            },'Issue professional design quote',{days:14,hours:0,revisions:0,deposit_cents:0});
            designPricing=pricingFields(designForm);
            block.append(designForm);
        }
        if(['requested','assigned','changes','quoted'].includes(req.state)&&req.kind!=='professional'){
            const partnerQuote=link('Partner quotations','/admin/commerce/partner-quotes/?'+new URLSearchParams({
                service:req.id,version:req.version_id??project.active_version??'',
                ...(req.manufacturing_options?{
                    technology:req.manufacturing_options.technology,material:req.manufacturing_options.material,
                    color:req.manufacturing_options.colors[0].label,
                    additional_colors:req.manufacturing_options.colors.slice(1).map(color=>color.label).join(', '),
                    finish:req.manufacturing_options.finish.label
                }:{}),
            }));
            block.append(partnerQuote);
            block.append(quickForm([['cents','number'],['note','textarea'],['days','number'],['version','text'],
                ['component_version_and_quantity_per_line','textarea'],['assembly_unit_cents','number']],
                async data=>{
                    const {component_version_and_quantity_per_line,assembly_unit_cents,...body}=data;
                    const components=(component_version_and_quantity_per_line??'').split(/\r?\n/)
                        .filter(line=>line.trim()).map(line=>{
                            const [version,quantity,...extra]=line.trim().split(/\s+/);
                            if(!quantity || extra.length || !/^\d+$/.test(quantity)) {
                                throw Error('Enter each component version ID followed by its quantity, one component per line.');
                            }
                            return {version,quantity:Number(quantity)};
                        });
                    await api(root+'/services/'+req.id+'/quote',{method:'POST',
                        body:{...body,components,assembly_unit_cents:assembly_unit_cents??0}});
                    await refreshProject();
                },
                'Issue quotation',{days:14,version:req.version_id??project.active_version}));
        }
        area.append(block);
    }
    for (const job of project.jobs) {
        const history = node('article');
        history.append(node('h3',methods[job.operation] ?? job.operation));
        history.append(node('p',(jobStates[job.status] ?? job.status)+' · '+job.progress+'% · Credit '+job.credit_state));
        history.append(node('p',job.provider+' '+job.model+(job.provider_task?' · Task '+job.provider_task:'')+' · '+job.polls+' status checks'));
        if(job.prompt)history.append(node('p',job.prompt,'note'));
        if(job.details)history.append(node('p',job.details));
        if(job.estimated_micros!==undefined){
            history.append(node('p',micros(job.estimated_micros)+' estimated · '+job.usage_status));
            if(job.accounted_micros!==null)history.append(node('p',micros(job.accounted_micros)+' recorded for budget accounting'));
            if(job.provider_cost!==null&&job.provider_currency)history.append(node('p',job.provider_currency+' '+job.provider_cost+' reported by provider'));
        }
        area.append(history);
    }
    if(!project.can_manage_usage)return;
    for (const job of project.jobs.filter(j => j.status === 'failed' && j.credit_state === 'spent')) {
        area.append(quickForm([['reason','textarea']],async body => {
            await api(root+'/jobs/'+job.id+'/restore-credit',{method:'POST',body});
            show('Credit restored. Provider accounting retained.');await refreshProject();
        },'Restore credit for a confirmed failure'));
    }
    for(const job of project.jobs.filter(j=>j.status==='reconcile')){
        const block=node('article');
        block.append(node('h3','Reconcile generation '+job.id),quickForm([
            ['task','text'],['release','checkbox'],['reason','textarea'],
        ],async body=>{await api(root+'/jobs/'+job.id+'/reconcile',{method:'POST',body});await refreshProject();},
        'Apply verified provider outcome',{task:job.provider_task}));
        area.append(block);
    }
}
const slicerParameters=['bed_width_mm','bed_depth_mm','bed_height_mm','nozzle_microns','layer_microns',
    'filament_microns','density_mg_per_cm3','infill_percent','perimeters'];
function profileEditor(profile){
    return quickForm([['name','text'],['enabled','checkbox'],...slicerParameters.map(name=>[name,'number'])],
        async body=>{
            const {name,enabled,...parameters}=body;
            await api(root+'/slicer',{method:'POST',body:{id:profile.id,revision:profile.revision,name,enabled,parameters}});
            show('Slicer profile saved.');
            await loadSlicerProfiles();
        },profile.revision?'Save profile':'Create profile',{...profile,...profile.parameters});
}
async function loadSlicerProfiles(){
    const status=$('slicer-status');
    try{
        const data=await api(root+'/slicer');
        status.textContent=data.available?'Slicer available for estimates.':'Slicer executable is unavailable.';
        const defaults={bed_width_mm:220,bed_depth_mm:220,bed_height_mm:250,nozzle_microns:400,
            layer_microns:200,filament_microns:1750,density_mg_per_cm3:1240,infill_percent:20,perimeters:2};
        $('slicer-profiles').replaceChildren(...data.profiles.map(profileEditor),
            profileEditor({id:crypto.randomUUID(),revision:0,parameters:defaults}));
    }catch(error){status.textContent=error.message;}
}
function slicerPanel(project){
    const panel=node('details');
    const content=node('div');
    panel.append(node('summary','Slicer estimates'),content);
    const url=root+'/projects/'+project.id;
    const refresh=async()=>{
        const [settings,history]=await Promise.all([api(root+'/slicer'),api(url+'/slices')]);
        const versions=project.versions.filter(v=>v.review?.decision==='approved'
            &&v.geometry?.coordinate_units==='mm'&&v.geometry.solid_volume>0);
        const profiles=settings.profiles.filter(p=>p.enabled);
        content.replaceChildren();
        if(!settings.available)content.append(node('p','Slicer executable is unavailable.'));
        else if(!versions.length||!profiles.length)content.append(node('p','Choose an approved closed model in millimetres and enable a slicer profile.'));
        else{
            const form=node('form');
            const [versionLabel,version]=input('Model version','select');
            const [profileLabel,profile]=input('Profile','select');
            version.replaceChildren(...versions.map(v=>new Option(v.id,v.id)));
            profile.replaceChildren(...profiles.map(p=>new Option(p.name,p.id)));
            form.append(versionLabel,profileLabel,node('button','Queue estimate'));
            let key=crypto.randomUUID();
            form.addEventListener('input',()=>{key=crypto.randomUUID();});
            formAction(form,async()=>{
                const chosen=profiles.find(p=>p.id===profile.value);
                await api(url+'/versions/'+version.value+'/slices',{method:'POST',
                    body:{id:key,profile:chosen.id,profile_revision:chosen.revision}});
                await refresh();
            });
            content.append(form);
        }
        for(const entry of history){
            const text=entry.profile_name+' · '+title(entry.status)+' · '+new Date(entry.created_at).toLocaleString();
            const results=entry.status==='complete'?' · '+Math.ceil(entry.seconds/60)+' min · '+entry.material_mg/1000+' g':'';
            content.append(node('p',text+results),node('p','Model '+entry.version_id));
        }
        if(history.some(row=>['queued','running'].includes(row.status))){
            content.append(button('Refresh estimates',refresh));
        }
    };
    panel.addEventListener('toggle',()=>{if(panel.open)refresh().catch(error=>{content.textContent=error.message;});});
    return panel;
}

const settingsDefs=[
    ...['enabled','professional','catalog','uploaded_models','customer_email','failure_email'].map(key=>[key,'checkbox']),
    ...['free_allowance','free_lifetime_days','projects_limit','versions_limit','storage_bytes','retention_days','queue_limit','concurrency',
        'project_generations','conversations_per_day','assistant_project_tokens','assistant_output_tokens'].map(key=>[key,'number']),
    controls('recurrence',['once','day','week','month','year']),controls('generation_mode',['manual','hybrid','automatic']),controls('pricing_visibility',['total','basic','detailed']),
    ['assistant_name','text'],['assistant_language','text'],['welcome','textarea'],['instructions','textarea'],['suggested_prompts','textarea'],['additional_safety_terms','textarea'],['admin_email','email']
];
const materialDefs=[
    ['name','text'],['enabled','checkbox'],
    ...['density_mg_per_cm3','cents_per_kg','speed_mm3_per_minute','printer_cents_hour','labor_cents','setup_cents',
        'shell_microns','infill_percent','support_percent','waste_percent','margin_basis_points','minimum_cents',
        'printer_width_mm','printer_height_mm','printer_depth_mm'].map(name=>[name,'number']),
];
const serviceDefs=['consultation_cents','hourly_cents','minimum_cents','fixed_cents','included_revisions','revision_cents',
    'estimated_days'].map(name=>[name,'number']);
function assistantControls(form){
    const templates=node('details');
    templates.append(node('summary','Assistant templates'));
    for(const method of configuration.assistant_methods){
        const [label,field]=input(methods[method]??title(method),'textarea',{
            maxLength:1200,value:configuration.settings.assistant_templates?.[method]??'',
        });
        field.dataset.template=method;
        templates.append(label);
    }
    const questions=node('details');
    const list=node('div');
    questions.append(node('summary','Required design questions'),list);
    function row(key='',text='',method=''){
        const entry=node('div');
        entry.dataset.designQuestion='';
        const [scopeLabel,scope]=input('Creation method','select');
        scope.dataset.questionScope='';
        scope.add(new Option('All creation methods',''));
        for(const name of configuration.assistant_methods)scope.add(new Option(methods[name]??title(name),name));
        scope.value=method;
        const [fieldLabel,field]=input('Specification field','select',{required:true});
        field.dataset.questionField='';
        field.add(new Option('Choose a field',''));
        for(const name of configuration.assistant_fields)field.add(new Option(title(name),name));
        field.value=key;
        const [questionLabel,question]=input('Question for the customer','text',{
            value:text,maxLength:240,required:true,
        });
        entry.append(scopeLabel,fieldLabel,questionLabel,button('Remove question',()=>entry.remove()));
        list.append(entry);
    }
    for(const [field,question] of Object.entries(configuration.settings.required_design_questions??{}))row(field,question);
    for(const [method,questions] of Object.entries(configuration.settings.required_design_questions_by_method??{})){
        for(const [field,question] of Object.entries(questions))row(field,question,method);
    }
    questions.append(button('Add required question',()=>{
        row();
    }));
    form.lastElementChild.before(templates,questions);
}

function assistantValues(form){
    const templates=Object.fromEntries([...form.querySelectorAll('[data-template]')]
        .map(field=>[field.dataset.template,field.value.trim()]).filter(([,value])=>value));
    const questions={},byMethod={};
    for(const row of form.querySelectorAll('[data-design-question]')){
        const field=row.querySelector('[data-question-field]').value;
        const scope=row.querySelector('[data-question-scope]').value;
        const target=scope?(byMethod[scope]??={}):questions;
        if(Object.hasOwn(target,field))throw new Error('Use one required question per field and creation method.');
        if(Object.keys(target).length>=12)throw new Error('Use up to 12 required questions per creation method.');
        target[field]=row.querySelector('input').value.trim();
    }
    return {assistant_templates:templates,required_design_questions:questions,required_design_questions_by_method:byMethod};
}

function designRevisionPanel(request,project){
    const panel=node('details');
    panel.dataset.designRevisions=request.id;
    panel.append(node('summary','Manage professional design revisions'));
    const content=node('div');
    panel.append(content);
    const endpoint=root+'/services/'+request.id;
    const load=async()=>{
        const {revisions,completion,allowance,digital_conversion}=await api(endpoint+'/design-revisions');
        const items=[];
        const balance=allowance.balance;
        items.push(node('p',balance.remaining+' additional revisions available ? '+balance.used+' used'));
        for(const quote of allowance.additional_quotes){
            items.push(node('p',quote.units+' additional revisions ? '+money(quote.amount_cents)+' ? '+(quote.decision??'Awaiting decision')));
        }
        if(!completion&&request.state!=='declined'){
            items.push(quickForm([['units','number'],['unit_cents','number'],['reason','textarea']],async body=>{
                await api(endpoint+'/revision-adjustments',{method:'POST',body});
                await load();
                show('Revision allowance adjusted.');
            },'Adjust revision allowance or rate'));
            const adjustment=items.at(-1).elements.units;
            adjustment.min='-49';
            adjustment.max='49';
            items.push(quickForm([['units','number'],['days','number'],['note','textarea']],async body=>{
                await api(endpoint+'/revision-quotes',{method:'POST',body});
                await load();
                show('Additional revision quotation shared.');
            },'Quote additional revisions',{units:1,days:14}));
        }
        if(completion)items.push(node('p','Professional design complete.'));
        if(digital_conversion?.approved_at){
            items.push(node('p','Private digital license authorized.'));
        }else if(digital_conversion){
            items.push(node('p','Set the digital policy and license terms on the final version before authorizing delivery.'));
            items.push(quickForm([['rights_confirmed','checkbox']],async body=>{
                await api(endpoint+'/design-digital',{method:'POST',body});
                await refreshProject();
                show('Private digital license authorized.');
            },'Authorize private digital delivery'));
            items.at(-1).elements.rights_confirmed.required=true;
            items.at(-1).elements.rights_confirmed.parentElement.firstChild.textContent='Distribution rights reviewed and confirmed';
        }
        for(const revision of revisions){
            const row=node('article');
            row.append(node('h4','Revision '+revision.number+(revision.final_candidate?' · Final candidate':'') ),
                node('p',revision.note),node('p',revision.decision?title(revision.decision):'Waiting for customer feedback'));
            if(revision.feedback)row.append(node('p',revision.feedback));
            items.push(row);
        }
        const latest=revisions[0];
        if(!completion&&latest?.final_candidate&&latest.decision==='approved'){
            items.push(button('Mark approved design complete',async()=>{
                await api(endpoint+'/design-completion',{method:'POST',body:{revision:latest.id}});
                await load();
                show('Professional design completed.');
            }));
        }else if(!completion&&request.assigned_to&&request.state!=='declined'){
            const form=node('form');
            const [modelBox,model]=input('Uploaded model version','select',{required:true});
            for(const [index,version] of project.versions.entries()){
                if(version.geometry)model.add(new Option('Version '+(project.versions.length-index)+
                    ' · '+(version.review?.decision??'Awaiting review'),version.id));
            }
            const [notesBox,notes]=input('Revision notes for customer','textarea',{required:true,maxLength:1200});
            const [finalBox,finalCandidate]=input('Request final design approval','checkbox');
            const submit=node('button','Share private revision');
            submit.disabled=!model.options.length;
            form.append(modelBox,notesBox,finalBox,submit);
            formAction(form,async()=>{
                if(finalCandidate.checked&&project.versions.find(item=>item.id===model.value)?.review?.decision!=='approved')
                    throw new Error('Approve the model in Studio before sharing it as the final candidate.');
                await api(endpoint+'/design-revisions',{method:'POST',body:{
                    previous:latest?.id??null,version:model.value,note:notes.value,final_candidate:finalCandidate.checked
                }});
                await load();
                show('Private design revision shared.');
            });
            items.push(form);
        }
        content.replaceChildren(...(items.length?items:[node('p','Assign a designer and upload a model to share a revision.')]));
    };
    panel.addEventListener('toggle',()=>{
        if(panel.open)load().catch(error=>{content.textContent=error.message;});
    });
    return panel;
}

async function loadPrintFonts(){
    const fonts=await api(root+'/print-fonts');
    $('print-fonts').replaceChildren(...fonts.map(font=>{
        const row=node('p',font.label+' · '+font.license+' · '+(font.enabled?'Enabled':'Disabled')+' ');
        row.append(button(font.enabled?'Disable':'Enable',async()=>{
            await api(root+'/print-fonts/'+font.id,{method:'PATCH',body:{enabled:!font.enabled}});
            await loadPrintFonts();
        }));
        return row;
    }));
}
function setupPrintFonts(){
    const form=$('print-font-upload');
    const [labelBox,label]=input('Typeface name','text',{maxLength:100,required:true});
    const [licenseBox,license]=input('Fabrication license and source','textarea',{maxLength:1000,required:true});
    const [fileBox,file]=input('Outline font','file',{accept:'.otf,.ttf',required:true});
    const [rightsBox,rights]=input('I confirm this license permits creating printable geometry for customers','checkbox',{required:true});
    form.append(labelBox,licenseBox,fileBox,rightsBox,node('button','Upload and review font'));
    formAction(form,async()=>{
        if(file.files[0].size>2*1024*1024)throw new Error('Choose a font under 2 MiB.');
        const bytes=new Uint8Array(await file.files[0].arrayBuffer());
        let binary='';
        for(let offset=0;offset<bytes.length;offset+=8192)binary+=String.fromCharCode(...bytes.subarray(offset,offset+8192));
        await api(root+'/print-fonts',{method:'POST',body:{label:label.value,license:license.value,
            fabrication_rights_confirmed:rights.checked,font_base64:btoa(binary)}});
        form.reset();
        await loadPrintFonts();
        show('Font uploaded. Enable it to make it available in Studio.');
    });
}
setupPrintFonts();

async function loadProductionProfiles(){
    const {profiles,swatches}=await api(root+'/manufacturing-options');
    const host=$('production-profiles');
    const swatchForm=node('form');
    const [nameBox,name]=input('Swatch name','text',{required:true,maxLength:80});
    const [hexBox,hex]=input('Swatch color','color',{value:'#0f172a'});
    const [enabledBox,enabled]=input('Swatch enabled','checkbox',{checked:true});
    let swatchId=crypto.randomUUID();
    const setSwatch=swatch=>{
        swatchId=swatch?.id??crypto.randomUUID();
        name.value=swatch?.label??'';
        hex.value=swatch?.hex??'#0f172a';
        enabled.checked=swatch?.enabled??true;
        name.focus();
    };
    const swatchList=node('div',undefined,'actions');
    for(const swatch of swatches)swatchList.append(button(swatch.label,()=>setSwatch(swatch)));
    swatchForm.append(nameBox,hexBox,enabledBox,node('button','Save swatch'),button('New swatch',()=>setSwatch()));
    formAction(swatchForm,async()=>{
        await api(root+'/manufacturing-options/swatch',{method:'POST',body:{
            id:swatchId,label:name.value,hex:hex.value,enabled:enabled.checked
        }});
        await loadProductionProfiles();
        show('Manufacturing swatch saved.');
    });
    const profileForm=node('form');
    const profileList=node('div',undefined,'actions');
    const setProfile=profile=>{
        const [materialBox,material]=input('Estimate material','select',{required:true});
        material.add(new Option('Select a material',''));
        for(const item of configuration.materials)material.add(new Option(item.name,item.name));
        material.value=profile?.material??'';
        const [techBox,technology]=input('Printing technology','text',{required:true,maxLength:80,value:profile?.technology??''});
        const [descriptionBox,description]=input('Material specifications','textarea',{required:true,maxLength:1200,value:profile?.specification??''});
        const [premiumBox,premium]=input('Material premium (CAD cents per item)','number',
            {required:true,min:0,max:1000000,step:1,value:profile?.material_premium_cents??0});
        const [maximumBox,maximum]=input('Maximum colors per version','number',{required:true,min:1,max:8,step:1,value:profile?.max_colors??1});
        const [activeBox,active]=input('Profile enabled','checkbox',{checked:profile?.enabled??true});
        const colors=node('fieldset');
        colors.append(node('legend','Available colors and per-item premiums'));
        const colorFields=swatches.map(swatch=>{
            const existing=profile?.colors.find(color=>color.id===swatch.id);
            const [colorBox,color]=input(swatch.label+(swatch.enabled?'':' (disabled)'),'checkbox',{checked:Boolean(existing)});
            const [centsBox,cents]=input('Premium (CAD cents)','number',
                {required:true,min:0,max:1000000,step:1,value:existing?.premium_cents??0});
            color.onchange=()=>{centsBox.hidden=cents.disabled=!color.checked;};
            color.onchange();
            const row=node('div');
            row.append(colorBox,centsBox);
            colors.append(row);
            return {id:swatch.id,color,cents};
        });
        const finishes=node('fieldset');
        finishes.append(node('legend','Available finishes and per-item premiums'));
        const finishRows=[];
        const addFinish=entry=>{
            const row=node('div');
            const [labelBox,label]=input('Finish','text',{required:true,maxLength:80,value:entry?.label??''});
            const [costBox,cost]=input('Premium (CAD cents)','number',{required:true,min:0,max:1000000,step:1,value:entry?.premium_cents??0});
            row.append(labelBox,costBox,button('Remove finish',()=>row.remove()));
            finishRows.push({row,label,cost});
            finishes.append(row);
        };
        for(const finish of profile?.finishes??[{label:'Standard',premium_cents:0}])addFinish(finish);
        profileForm.replaceChildren(materialBox,techBox,descriptionBox,premiumBox,maximumBox,activeBox,colors,
            finishes,button('Add finish',()=>addFinish()),node('button','Save manufacturing profile'));
        const id=profile?.id??crypto.randomUUID();
        profileForm.onsubmit=async event=>{
            event.preventDefault();
            const button=event.submitter;
            if(button)button.disabled=true;
            try{
                await api(root+'/manufacturing-options/profile',{method:'POST',body:{
                    id,revision:profile?.revision??0,material:material.value,technology:technology.value,
                    specification:description.value,material_premium_cents:Number(premium.value),max_colors:Number(maximum.value),
                    enabled:active.checked,colors:colorFields.filter(entry=>entry.color.checked)
                        .map(entry=>({id:entry.id,premium_cents:Number(entry.cents.value)})),
                    finishes:finishRows.filter(entry=>entry.row.isConnected)
                        .map(entry=>({label:entry.label.value,premium_cents:Number(entry.cost.value)}))
                }});
                await loadProductionProfiles();
                show('Manufacturing profile saved.');
            }catch(error){show(error.message,true);}
            finally{if(button)button.disabled=false;}
        };
    };
    for(const item of profiles)profileList.append(button(item.material+' / '+item.technology,()=>setProfile(item)));
    profileList.append(button('New profile',()=>setProfile()));
    if(profiles.length)setProfile(profiles[0]);
    host.replaceChildren(swatchList,swatchForm,profileList,profileForm);
}

async function config(){
    const output=$('configuration-status');output.textContent='Loading settings…';
    try{configuration=await api(root+'/configuration');}
    catch(error){output.textContent=error.message;return;}
    output.textContent='Budget values are in millionths of a Canadian dollar.';
    await Promise.all([loadSlicerProfiles(),loadPrintFonts(),loadProductionProfiles()]);
    const providers=[];
    for(const p of configuration.providers){
        const provider=node('article');provider.append(node('h3',p.name==='openai'?'OpenAI':'Tripo AI'));
        provider.append(node('p',p.credential_configured?'Credential configured.':'No credential configured.'));
        provider.append(quickForm([['enabled','checkbox'],controls('model',configuration.available_models[p.name]),
            ...['timeout_seconds','retry_limit','daily_micros','monthly_micros','customer_daily_micros','reserve_micros',
                'input_micros_per_million','output_micros_per_million'].map(name=>[name,'number']),
            ...(p.name==='tripo'?['text_enabled','image_enabled','multiview_enabled','retopology_enabled','texturing_enabled','format_conversion_enabled','smart_uv_enabled','print_check_enabled','print_repair_enabled','mesh_segmentation_enabled','mesh_completion_enabled'].map(name=>[name,'checkbox']):[])
        ],async body=>{
            await api(root+'/providers/'+p.name,{method:'POST',body:{...p,...body}});
            show('Provider settings saved.');await config();
        },'Save provider',p));
        const cred=quickForm([['key','password'],['password','password']],async(body,form)=>{
            if(!body.key&&!confirm('Remove the active credential and disable new requests for this provider?'))return;
            await api(root+'/providers/'+p.name+'/credential',{method:'POST',body});
            form.reset();show('Credential settings saved.');await config();
        },'Save or remove credential');
        cred.elements.key.autocomplete='off';
        provider.append(node('p','Enter your staff password to replace the key. Leave the key blank to remove it.'),cred,
            button('Test connection',async()=>{
                await api(root+'/providers/'+p.name+'/test',{method:'POST'});
                show('Credential and endpoint check passed.');
            }));
        providers.push(provider);
    }
    $('provider-forms').replaceChildren(...providers);
    fieldset($('settings'),settingsDefs,configuration.settings);
    assistantControls($('settings'));
    fieldset($('professional'),serviceDefs,configuration.professional_policy);
    fieldset($('material'),materialDefs,{enabled:true,shell_microns:800,infill_percent:20});
    $('material-list').replaceChildren(...configuration.materials.map(m=>button('Edit '+m.name,()=>{
        fieldset($('material'),materialDefs,m);$('material').elements.name.focus();
    })));
}
formAction($('queue-filters'),async()=>{page=1;await list();});
formAction($('settings'),async form=>{
    const body={...values(form),...assistantValues(form),additional_safety_terms:form.elements.additional_safety_terms.value,
        revision:configuration.settings.revision};
    body.assistant_language=body.assistant_language?.trim()||'auto';
    await api(root+'/configuration',{method:'POST',body});
    show('Studio settings saved.');await config();
});
formAction($('material'),async form=>{await api(root+'/materials',{method:'POST',body:values(form)});show('Material saved.');await config();});
formAction($('professional'),async form=>{await api(root+'/professional-policy',{method:'POST',body:values(form)});show('Service pricing saved.');});
fieldset($('allowances'),[['customer','text'],['free_allowance','number'],['free_lifetime_days','number'],
    ['daily_micros','number'],['generations_per_project','number'],['model_jobs_per_day','number'],
    ['conversations_per_day','number'],controls('pricing_visibility',['','total','basic','detailed']),
    ['suspended','checkbox'],['reason','textarea']],{},'Save override');
$('allowances').append(button('Load customer limits',loadCustomerAllowance));
fieldset($('grants'),[['customer','text'],['amount','number'],['expires_days','number'],['reason','textarea']],{},'Grant credits');
formAction($('allowances'),async form=>{
    const {customer,...body}=values(form);
    await api(root+'/customers/'+encodeURIComponent(customer),{method:'POST',body});show('Customer override saved.');
});
formAction($('grants'),async form=>{
    const {customer,...body}=values(form);
    await api(root+'/customers/'+encodeURIComponent(customer)+'/grants',{method:'POST',body});show('Credits granted.');
    form.elements.amount.value='';form.elements.reason.value='';
});
$('load-finance').onclick=async()=>{
    try{
        const [data,alerts]=await Promise.all([api(root+'/finance'),api(root+'/alerts')]);
        const table=node('table'), head=node('tr');
        for(const label of ['Provider','Operation','State','Requests','Estimated CAD','Reserved CAD','Input tokens','Output tokens'])head.append(node('th',label));
        const header=node('thead');header.append(head);table.append(header);
        const body=node('tbody');
        for(const r of data.totals){
            const row=node('tr');
            for(const value of [r.provider,r.operation,r.status,r.requests,micros(r.estimated_spend_micros),
                r.status==='reserved'||r.status==='uncertain'?micros(r.reservation_micros):'—',r.input_tokens??'—',r.output_tokens??'—'])
                row.append(node('td',String(value)));
            body.append(row);
        }
        table.append(body);
        const wrap=node('div',undefined,'records');wrap.append(table);
        const provider=node('ul');
        for(const r of data.usage.filter(row=>row.provider_cost||row.provider_credits))provider.append(node('li',
            r.operation+' · '+(r.provider_cost??'—')+' '+(r.provider_currency??'')+' · '+(r.provider_credits??'—')+' provider credits'));
        $('finance').replaceChildren(node('p','Paid Studio manufacturing revenue '+money(data.revenue)),wrap,provider);
    }catch(error){show(error.message,true);}
};
$('configuration').addEventListener('toggle',()=>{if($('configuration').open&&!configuration)config().catch(e=>show(e.message));});
list().catch(e=>show(e.message));

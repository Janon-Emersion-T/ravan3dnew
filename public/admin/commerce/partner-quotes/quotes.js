import { $, api, button, formAction, input, money, node, show } from '/studio/ui.js';

const query=new URLSearchParams(location.search);
const service=query.get('service');
const base='/api/admin/manufacturing';
const requestForm=$('request');
const invitationForm=$('invitations');
const provinces=['AB','BC','MB','NB','NL','NS','NT','NU','ON','PE','QC','SK','YT'];
const destinations=[['Send to Ravan3D','ravan'],['Direct to customer','direct'],['Collection','collection']];
const rows=[
    ['Approved model version','version','text',true,query.get('version')??''],
    ['Printing technology','technology','text',true,query.get('technology')??'FDM'],
    ['Material','material','text',true,query.get('material')??'PLA'],
    ['Primary color','color','text',false,query.get('color')??''],
    ['Additional required colors (comma-separated)','additional_colors','text',false,query.get('additional_colors')??''],
    ['Finish','finish','text',false,query.get('finish')??''],
    ['Required tolerance (?m)','tolerance_microns','number'],
    ['Smallest required feature (?m)','minimum_feature_microns','number'],
    ['Width (mm)','width_mm','number',true],['Depth (mm)','depth_mm','number',true],['Height (mm)','height_mm','number',true],
    ['Quantity','quantity','number',true,1],['Service province','province','select',true,'ON'],
    ['Destination','destination','select',true,'ravan'],['Instructions for partners','instructions','textarea'],
    ['Request validity (days)','validity_days','number',true,14],
    ['Share the approved GLB with invited partners','share_model','checkbox'],
];
let draft;

for(const [title,key,type,required,value] of rows){
    const [label,control]=input(title,type,{name:key,required:Boolean(required)});
    if(key==='province')control.append(...provinces.map(code=>new Option(code,code)));
    if(key==='destination')control.append(...destinations.map(([name,id])=>new Option(name,id)));
    if(type==='number'){control.min=1;control.step=1;}
    if(type!=='checkbox')control.value=value??'';
    requestForm.append(label);
}
requestForm.append(node('button','Find eligible partners'));
requestForm.addEventListener('input',()=>{invitationForm.hidden=true;draft=null;});

formAction(requestForm,async()=>{
    const fields=requestForm.elements;
    const data=Object.fromEntries(rows.map(([,key,type])=>[key,type==='number'?Number(fields[key].value)
        :type==='checkbox'?fields[key].checked:fields[key].value.trim()]));
    const {version,validity_days,share_model,...specification}=data;
    specification.additional_colors=specification.additional_colors.split(',').map(color=>color.trim()).filter(Boolean);
    specification.tolerance_microns=specification.tolerance_microns||null;
    specification.minimum_feature_microns=specification.minimum_feature_microns||null;
    const candidates=await api(base+'/quote-candidates',{method:'POST',body:specification});
    draft={version,validity_days,share_model,specification};
    const list=$('candidate-list');
    list.replaceChildren(node('legend','Eligible partner capabilities'));
    for(const offer of candidates){
        const [label,box]=input(offer.company+' · '+offer.location+' · '+money(offer.expected_cents),'checkbox',{name:'offer'});
        box.value=offer.id;
        list.append(label);
    }
    invitationForm.hidden=candidates.length===0;
    if(candidates.length===0)show('No partner capabilities match these specifications.');
});
formAction(invitationForm,async()=>{
    const offers=Array.from(invitationForm.querySelectorAll('input:checked'),field=>field.value);
    if(!draft||offers.length===0)throw new Error('Choose at least one available partner.');
    await api(base+'/services/'+service+'/quotes',{method:'POST',body:{...draft,offers}});
    invitationForm.hidden=true;
    await load();show('Quotation requests sent to the selected partners.');
});

function retailForm(batch){
    const form=node('form'), preview=node('p');
    const fields=[
        ['AI expense recovery (CAD cents)','ai_cents','number',0],
        ['Design expense (CAD cents)','design_cents','number',0],
        ['Customization expense (CAD cents)','customization_cents','number',0],
        ['Other expense (CAD cents)','extra_cents','number',0],
        ['Quotation validity (days)','days','number',14],
        ['Note for the customer','note','textarea',''],
    ];
    form.append(node('h3','Issue a retail quotation'));
    for(const [title,key,type,value] of fields){
        const [label,field]=input(title,type,{name:key,required:true});
        field.value=value;
        if(type==='number'){field.min=key==='days'?1:0;field.step=1;}
        form.append(label);
    }
    let amount=null;
    const issue=button('Issue customer quotation',async()=>{
        const details=calculate();
        if(amount===null)throw new Error('Review the current customer price first.');
        await api('/api/admin/studio/services/'+service+'/quote',{method:'POST',body:{
            cents:0,note:form.elements.note.value,days:Number(form.elements.days.value),
            partner_price:{...details,expected_cents:amount},
        }});
        show('Customer quotation issued in Studio.');
        amount=null;issue.hidden=true;
    });
    issue.hidden=true;
    form.addEventListener('input',()=>{amount=null;issue.hidden=true;preview.textContent='';});
    function calculate(){
        const result={approval:batch.id};
        for(const [,key,type] of fields){
            if(type==='number'&&key!=='days')result[key]=Number(form.elements[key].value);
        }
        return result;
    }
    formAction(form,async()=>{
        const result=await api(base+'/services/'+service+'/retail-preview',{method:'POST',body:calculate()});
        amount=result.amount_cents;
        preview.textContent=result.quantity+' items · '+money(amount)+' before tax'+
            (result.calculation.discount_cents?' · Membership discount '+money(result.calculation.discount_cents):'');
        issue.hidden=false;
    });
    form.append(node('button','Preview retail price'),preview,issue);
    return form;
}

async function pricingPolicy(){
    const endpoint=base+'/retail-policy';
    const policy=await api(endpoint);
    const panel=$('policy-panel'), form=$('policy');
    panel.hidden=false;
    const fields=[
        ['Cost calculation','method','select'],['Markup or target margin (basis points)','rate_basis_points','number'],
        ['Estimated payment fee (basis points)','payment_basis_points','number'],
        ['Estimated fixed payment fee (CAD cents)','payment_fixed_cents','number'],
        ['Packaging per order (CAD cents)','packaging_cents','number'],['Additional overhead (CAD cents)','overhead_cents','number'],
        ['Minimum selling price (CAD cents)','minimum_cents','number'],['Apply eligible membership discount','membership_discount','checkbox'],
    ];
    for(const [label,key,type] of fields){
        const [wrapper,field]=input(label,type,{name:key,required:type!=='checkbox'});
        if(type==='select')field.append(new Option('Markup on cost','markup'),new Option('Target profit margin','margin'));
        if(type==='checkbox')field.checked=policy[key]; else field.value=policy[key];
        if(type==='number'){field.min=0;field.step=1;}
        form.append(wrapper);
    }
    form.append(node('button','Save pricing policy'));
    formAction(form,async()=>{
        const data={revision:policy.revision};
        for(const [,key,type] of fields){
            const field=form.elements[key];
            data[key]=type==='checkbox'?field.checked:type==='number'?Number(field.value):field.value;
        }
        await api(endpoint,{method:'POST',body:data});
        policy.revision=(await api(endpoint)).revision;
        show('Pricing policy saved.');
    });
}

async function selectionPolicy(){
    const path=base+'/selection-policy';
    const policy=await api(path);
    const form=$('selection-policy');
    $('selection-panel').hidden=false;
    const weights=[['Manufacturing cost','manufacturing_weight'],['Shipping cost','shipping_weight'],
        ['Turnaround','time_weight'],['Quality history','quality_weight'],['Reliability','reliability_weight'],
        ['Partner priority','priority_weight']];
    const [label,mode]=input('Selection mode','select',{name:'mode'});
    mode.append(new Option('Manual','manual'),new Option('Hybrid · recommend on request','hybrid'),
        new Option('Automatic · refresh recommendation with responses','automatic'));
    mode.value=policy.mode;
    form.append(label);
    for(const [title,key] of weights){
        const [wrapper,field]=input(title+' weight','number',{name:key,min:0,max:100,step:1,required:true});
        field.value=policy[key];
        form.append(wrapper);
    }
    form.append(node('button','Save selection policy'));
    formAction(form,async()=>{
        const data={revision:policy.revision,mode:mode.value};
        for(const [,key] of weights)data[key]=Number(form.elements[key].value);
        await api(path,{method:'POST',body:data});
        policy.revision=(await api(path)).revision;
        show('Selection policy saved.');
    });
}

function invitationCard(batch,invite){
    const group=node('section');
    group.append(node('h3',invite.partner));
    if(invite.declined)group.append(node('p','Partner declined'));
    for(const [index,quote] of invite.quotes.entries()){
        const item=node('div');
        const terms=quote.terms;
        const label=quote.rejected?'Rejected':quote.expired?'Expired':index===0?'Latest':'Superseded';
        item.append(node('h4','Revision '+quote.revision+' · '+label+' · '+money(quote.total_cents)),
            node('p','Unit '+money(terms.unit_cents)+' · Setup '+money(terms.setup_cents)+' · Shipping '+money(terms.shipping_cents)),
            node('p',terms.weight_g+' g per piece · '+terms.print_minutes+' minutes · Completes '+new Date(terms.completes_at).toLocaleDateString()),
            node('p','Expires '+new Date(terms.expires_at).toLocaleString()));
        if(terms.restrictions)item.append(node('p',terms.restrictions));
        if(batch.state==='open'&&!invite.declined&&!quote.rejected&&!quote.expired&&index===0){
            const [override,reason]=input('Override reason, if selecting a different quote','text',{maxLength:1000});
            item.append(override,button('Approve partner quotation',async()=>{
                await api(base+'/invitations/'+invite.id+'/approve',{method:'POST',
                    body:{response:quote.id,override_reason:reason.value.trim()}});
                await load();show('Partner cost snapshot approved.');
            }),button('Reject quotation',async()=>{
                await api(base+'/invitations/'+invite.id+'/quotes/'+quote.id+'/reject',{method:'POST'});
                await load();show('Quotation rejected.');
            }));
        }
        group.append(item);
    }
    if(invite.quotes.length===0)group.append(node('p','Awaiting quotation'));
    for(const message of invite.messages)group.append(node('p',(message.side==='staff'?'Ravan3D':'Partner')+' · '+message.body));
    if(batch.state==='open'&&!invite.declined){
        const form=node('form');
        const [label,field]=input('Reply to this partner','textarea',{name:'body',required:true,maxLength:1500});
        form.append(label,node('button','Send private reply'));
        formAction(form,async()=>{
            await api(base+'/invitations/'+invite.id+'/messages',{method:'POST',body:{body:field.value}});
            await load();show('Reply sent.');
        });
        group.append(form);
    }
    return group;
}

async function load(){
    if(!service)throw new Error('Open this page from a Studio manufacturing request.');
    const batches=await api(base+'/services/'+service+'/quotes');
    $('request-controls').hidden=batches.some(row=>row.state==='open');
    const target=$('requests');
    target.replaceChildren();
    for(const batch of batches){
        const card=node('section');
        card.append(node('h2',batch.specification.quantity+' × '+batch.specification.material),
            node('p',batch.state+' · '+new Date(batch.created_at).toLocaleDateString()));
        if(batch.approval)card.append(node('p','Approved partner cost '+money(batch.approval.total_cents)),retailForm(batch));
        if(batch.recommendation?.ranking.length){
            const ordered=node('ol');
            ordered.append(...batch.recommendation.ranking.map(row=>node('li',row.name+' · '+(row.score/100).toFixed(2)+' / 100')));
            card.append(node('h3','Last partner comparison'),ordered);
        }
        if(batch.state==='open')card.append(button('Compare eligible quotations',async()=>{
            const result=await api(base+'/quotes/'+batch.id+'/recommend',{method:'POST'});
            await load();
            show(result.ranking.length?'Comparison updated. Staff approval is required.':'No eligible current quotations.');
        }));
        if(batch.state==='open')card.append(button('Close quotation request',async()=>{
            await api(base+'/quotes/'+batch.id+'/cancel',{method:'POST'});
            await load();show('Quotation request closed.');
        }));
        card.append(...batch.invitations.map(invite=>invitationCard(batch,invite)));
        target.append(card);
    }
    if(batches.length===0)target.append(node('p','No requests sent.'));
}
load().catch(error=>show(error.message,true));
pricingPolicy().catch(error=>{if(error.status!==401&&error.status!==403)show(error.message,true);});
selectionPolicy().catch(error=>{if(error.status!==401&&error.status!==403)show(error.message,true);});

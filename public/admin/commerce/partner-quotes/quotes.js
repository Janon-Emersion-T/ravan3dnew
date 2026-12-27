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
    ['Printing technology','technology','text',true,'FDM'],
    ['Material','material','text',true,'PLA'],['Color','color','text'],['Finish','finish','text'],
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
            item.append(button('Approve partner quotation',async()=>{
                await api(base+'/invitations/'+invite.id+'/approve',{method:'POST',body:{response:quote.id}});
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
        if(batch.approval)card.append(node('p','Approved partner cost '+money(batch.approval.total_cents)));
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

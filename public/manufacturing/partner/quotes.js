import { $, api, button, formAction, input, money, node, show } from '/studio/ui.js';

const base='/api/manufacturing/partner/quotes';
const fields=[
    ['Manufacturing cost per item (CAD cents)','unit_cents','number'],
    ['Setup (CAD cents)','setup_cents','number'],['Shipping (CAD cents)','shipping_cents','number'],
    ['Estimated weight per unit (g)','weight_g','number'],['Estimated production time (minutes)','print_minutes','number'],
    ['Estimated completion','completes_at','datetime-local'],['Quotation expires','expires_at','datetime-local'],
    ['Restrictions or qualifications','restrictions','textarea'],
];
const stateLabels={open:'Open',approved:'Approved',closed:'Closed',expired:'Expired',declined:'Declined',cancelled:'Cancelled'};

async function download(id,format='glb'){
    const response=await fetch(base+'/'+id+'/file?format='+format,{method:'POST',cache:'no-store'});
    if(!response.ok)throw new Error('The approved model is unavailable.');
    const url=URL.createObjectURL(await response.blob());
    const link=node('a');
    link.href=url;link.download=format==='stl'?'approved-model-mm.stl':'approved-model.glb';link.click();
    setTimeout(()=>URL.revokeObjectURL(url),1000);
}
function localDate(raw){
    const time=new Date(raw);
    return new Date(time.getTime()-time.getTimezoneOffset()*60000).toISOString().slice(0,16);
}
function quotationForm(row){
    const form=node('form');
    const previous=row.quotes[0]?.terms;
    const key=crypto.randomUUID();
    for(const [title,name,type] of fields){
        const [label,field]=input(title,type,{name,required:type!=='textarea'});
        if(type==='number'){field.step=1;field.min=name.endsWith('_cents')?0:1;}
        const prior=previous?.[name];
        if(prior!==undefined)field.value=type==='datetime-local'?localDate(prior):prior;
        form.append(label);
    }
    form.append(node('button',previous?'Submit revised quotation':'Submit quotation'));
    formAction(form,async()=>{
        const terms=Object.fromEntries(fields.map(([,name,type])=>{
            const value=form.elements[name].value;
            return [name,type==='number'?Number(value):type==='datetime-local'?new Date(value).toISOString():value];
        }));
        await api(base+'/'+row.id+'/respond',{method:'POST',body:{key,terms}});
        await load();show('Quotation submitted.');
    });
    return form;
}
function clarificationForm(row){
    const form=node('form');
    const [label,field]=input('Message to Ravan3D','textarea',{name:'body',required:true,maxLength:1500});
    const [actions,select]=input('Action','select',{name:'action'});
    select.append(new Option('Request clarification','messages'),new Option('Decline request','decline'));
    form.append(actions,label,node('button','Send message'));
    formAction(form,async()=>{
        await api(base+'/'+row.id+'/'+select.value,{method:'POST',body:{body:field.value}});
        await load();show('Response recorded.');
    });
    return form;
}
function card(row){
    const spec=row.specification;
    const card=node('section');
    card.append(node('h3',spec.quantity+' × '+[spec.technology,spec.material,spec.color,spec.finish].filter(Boolean).join(' · ')),
        node('p',spec.width_mm+' × '+spec.depth_mm+' × '+spec.height_mm+' mm · '+spec.province),
        node('p',stateLabels[row.state]+' · Request deadline '+new Date(row.expires_at).toLocaleString()));
    if(spec.instructions)card.append(node('p',spec.instructions));
    for(const quote of row.quotes)card.append(node('p','Revision '+quote.revision+' · '+money(quote.total_cents)+(quote.rejected?' · Rejected':'')));
    for(const message of row.messages)card.append(node('p',(message.side==='staff'?'Ravan3D':'You')+' · '+message.body));
    if(row.state==='open'){
        if(row.share_model){
            card.append(button('Download quotation GLB',()=>download(row.id)));
            if(row.stl_available)card.append(button('Download quotation STL (mm)',()=>download(row.id,'stl')));
        }
        card.append(clarificationForm(row),quotationForm(row));
    }
    return card;
}
async function load(){
    const rows=await api(base);
    $('quote-requests').replaceChildren(...(rows.length?rows.map(card):[node('p','No quotation requests.')]));
}
load().catch(error=>show(error.message,true));

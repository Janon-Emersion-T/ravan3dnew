import { $, api, formAction, input, money, node, show } from '/studio/ui.js';
import { localDateInput, stages as labels } from '/manufacturing/stages.js';
import { inspections } from '/manufacturing/inspections.js';
import { shipments } from '/manufacturing/shipments.js';
import { invoiceLedger } from '/manufacturing/finance.js';
import { assignmentMessages } from '/manufacturing/messages.js';

const endpoint='/api/admin/manufacturing';
const query=new URLSearchParams(location.search);
const search=$('search');
const work=$('work');
let order=query.get('order')??'';
search.elements.order.value=order;
const terminalFailure=new Set(['cancelled','rejected']);

function assignmentForm(line,offers,previous){
    const form=node('form');
    const [capability,select]=input('Partner capability','select',{required:true,name:'offer'});
    select.replaceChildren(new Option('Select a capability',''),...offers.map(offer=>new Option(offer.name,offer.id)));
    const [destination,direction]=input('Destination','select',{name:'destination'});
    direction.replaceChildren(new Option('Deliver to Ravan3D','ravan'),new Option('Deliver directly to customer','direct'),
        new Option('Collection at partner location','collection'));
    const [guidance,instruction]=input('Manufacturing instructions','textarea',{name:'instruction',maxLength:1000});
    const key=crypto.randomUUID();
    const [channel,method]=input('Assignment channel','select',{name:'channel'});
    method.replaceChildren(new Option('Manual record','manual'),new Option('Send to partner portal','portal'));
    const [file,share]=input('Share approved Studio model after acceptance','checkbox',{name:'file'});
    file.hidden=true;
    method.addEventListener('change',()=>{file.hidden=method.value!=='portal';if(file.hidden)share.checked=false;});
    form.append(capability,destination,channel,file,guidance);
    const [replacementReason,reason]=input('Reason for replacing the prior assignment','textarea',{
        name:'reassignment_reason',maxLength:1000,required:Boolean(previous),
    });
    if(previous){
        direction.value=previous.destination;
        form.append(replacementReason);
    }
    form.append(node('button',previous?'Issue replacement assignment':'Record assignment'));
    formAction(form,async()=>{
        await api(endpoint+'/orders/'+order+'/lines/'+line.id,{method:'POST',
            body:{key,offer_id:select.value,destination:direction.value,instruction:instruction.value,
                channel:method.value,share_approved_file:share.checked,
                replaces_assignment_id:previous?.id,reassignment_reason:previous?reason.value:undefined}});
        await load();
        show(previous?'Replacement assignment recorded.':'Manufacturing assignment recorded.');
    });
    return form;
}

function assignmentDetail(row){
    const section=node('section');
    section.append(node('h3',row.cost.partner+' · '+labels[row.state]),node('p','Estimated partner charge '+money(row.cost.total_cents)));
    if(row.replaces_assignment_id)section.append(node('p','Replaced assignment '+row.replaces_assignment_id+' ? '+row.reassignment_reason));
    if(row.estimated_completion)section.append(node('p','Estimated completion '+new Date(row.estimated_completion).toLocaleString()));
    const history=node('ul');
    for(const event of row.events){
        history.append(node('li',labels[event.state]+(event.note?' · '+event.note:'')));
    }
    section.append(history,inspections(endpoint+'/assignments/'+row.id+'/inspections',row));
    section.append(invoiceLedger(endpoint+'/assignments/'+row.id+'/invoices',true));
    section.append(assignmentMessages(endpoint+'/assignments/'+row.id+'/messages',row.unread_messages));
    if(row.destination!=='collection')section.append(shipments(endpoint+'/assignments/'+row.id+'/shipments',true,load));
    if(!row.next.length)return section;
    const form=node('form');
    const [stage,select]=input('Manufacturing status','select',{name:'state'});
    const estimateAllowed=['accepted','preparation','printing','post_processing','quality_check','rework','packaging'].includes(row.state);
    select.replaceChildren(...(estimateAllowed?[new Option('Keep current stage',row.state)]:[]),
        ...row.next.map(state=>new Option(labels[state],state)));
    const [dateField,estimate]=input('Estimated completion (local time)','datetime-local',{
        value:row.estimated_completion?localDateInput(row.estimated_completion):'',
    });
    estimate.defaultValue=estimate.value;
    const [comment,note]=input('Notes (required for rework, rejection or cancellation)','textarea',{name:'note',maxLength:1000});
    form.append(stage,dateField,comment,node('button','Update status'));
    formAction(form,async()=>{
        await api(endpoint+'/assignments/'+row.id,{method:'POST',body:{
            state:select.value,note:note.value,revision:row.revision,
            estimated_completion:estimate.value&&estimate.value!==estimate.defaultValue?new Date(estimate.value).toISOString():null,
        }});
        await load();
        show('Manufacturing status recorded.');
    });
    section.append(form);
    return section;
}

async function load(){
    work.replaceChildren();
    if(!order)return;
    const [record,offers]=await Promise.all([api(endpoint+'/orders/'+order),api(endpoint+'/offers')]);
    if(record.items.length===0){work.append(node('p','This order has no items requiring partner production.'));return;}
    for(const line of record.items){
        const section=node('section');
        section.append(node('h2',line.quantity+' × '+line.name));
        section.append(...line.assignments.map(assignmentDetail));
        const active=line.assignments.some(row=>!terminalFailure.has(row.state));
        if(!active&&record.status==='paid')section.append(assignmentForm(line,offers,line.assignments[0]));
        work.append(section);
    }
}

formAction(search,async()=>{
    const value=search.elements.order.value.trim();
    if(!/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(value))throw new Error('Enter a valid order UUID.');
    order=value;
    history.replaceState(null,'','?order='+encodeURIComponent(order));
    await load();
});
async function loadWorkflow(){
    const panel=$('workflow');
    const form=$('workflow-form');
    let policy;
    try{policy=await api(endpoint+'/workflow');}
    catch(error){if(error.status===401||error.status===403)return;throw error;}
    const options=[
        ['Require preparation before printing','preparation'],
        ['Require post-processing before inspection','post_processing'],
        ['Require packaging after inspection','packaging'],
        ['Allow partners to report progress','partner_progress'],
        ['Require a staff inspection result','require_inspection'],
    ];
    for(const [label,key] of options){
        const [wrapper,control]=input(label,'checkbox',{name:key,checked:policy[key]});
        form.append(wrapper);
    }
    form.append(node('button','Save workflow'));
    formAction(form,async()=>{
        const payload={revision:policy.revision};
        for(const [,key] of options)payload[key]=form.elements[key].checked;
        await api(endpoint+'/workflow',{method:'POST',body:payload});
        policy=await api(endpoint+'/workflow');
        await load();
        show('Manufacturing workflow saved.');
    });
    panel.hidden=false;
}
loadWorkflow().catch(error=>show(error.message,true));
load().catch(error=>show(error.message,true));

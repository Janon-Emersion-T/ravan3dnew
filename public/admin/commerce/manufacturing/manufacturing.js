import { $, api, button, formAction, input, link, money, node, show } from '/studio/ui.js';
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

const queueForm=$('queue-filters');
const queueStages={allocation:'Needs allocation',production:'In production',ready:'Ready for handoff',
    transit:'In transit',reconciliation:'Needs reconciliation',held:'Payment hold',complete:'Complete'};
let queuePage=1;
async function loadQueue(){
    const query=new URLSearchParams(new FormData(queueForm));
    query.set('page',queuePage);
    const result=await api(endpoint+'/queue?'+query);
    $('queue-status').textContent=result.items.length?'':'No manufacturing work matches these filters.';
    $('queue-work').replaceChildren(...result.items.map(line=>{
        const entry=node('article');
        entry.append(node('h3',line.name+' · '+queueStages[line.stage]),
            node('p',line.quantity+' ordered · '+line.allocated+' allocated · '+line.manufactured+' manufactured · '+line.delivered+' delivered'));
        if(line.estimated_completion)entry.append(node('p','Next estimated completion '+new Date(line.estimated_completion).toLocaleString()));
        entry.append(link('Open order '+line.order_id,'?order='+encodeURIComponent(line.order_id)));
        return entry;
    }));
    const pages=[];
    if(queuePage>1)pages.push(button('Previous orders',()=>{queuePage--;return loadQueue();}));
    if(result.has_more)pages.push(button('More orders',()=>{queuePage++;return loadQueue();}));
    $('queue-pages').replaceChildren(...pages);
}
formAction(queueForm,async()=>{queuePage=1;await loadQueue();});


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
    const remaining=line.quantity-line.committed_quantity;
    const [units,quantity]=input('Allocation quantity','number',{
        name:'quantity',required:true,min:1,max:remaining,step:1,
        value:previous?.quantity??remaining,readOnly:Boolean(previous),
    });
    const [approvalLabel,approval]=input('Approved partner quote','select',{name:'cost_approval_id'});
    const eligibleQuotes=line.cost_approvals.filter(quote=>quote.quantity<=remaining
        && (!previous||previous.quantity===quote.quantity));
    approval.replaceChildren(new Option('Use the applicable partner rate',''),
        ...eligibleQuotes.map(quote=>new Option(
            quote.partner+' · '+quote.quantity+' units · '+money(quote.total_cents),quote.id)));
    approvalLabel.hidden=eligibleQuotes.length===0;
    approval.addEventListener('change',()=>{
        const selected=eligibleQuotes.find(quote=>quote.id===approval.value);
        if(!selected)return;
        select.value=selected.offer_id;
        direction.value=selected.destination;
        quantity.value=selected.quantity;
    });
    form.append(capability,destination,units,approvalLabel,channel,file,guidance);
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
                quantity:Number(quantity.value),cost_approval_id:approval.value||undefined,
                channel:method.value,share_approved_file:share.checked,
                replaces_assignment_id:previous?.id,reassignment_reason:previous?reason.value:undefined}});
        await load();
        show(previous?'Replacement assignment recorded.':'Manufacturing assignment recorded.');
    });
    return form;
}

function assignmentDetail(row){
    const section=node('section');
    section.append(node('h3',row.cost.partner+' · '+labels[row.state]),node('p',row.quantity+' units · Estimated partner charge '+money(row.cost.total_cents)));
    if(row.replaces_assignment_id)section.append(node('p','Replaced assignment '+row.replaces_assignment_id+' ? '+row.reassignment_reason));
    if(row.estimated_completion)section.append(node('p','Estimated completion '+new Date(row.estimated_completion).toLocaleString()));
    const history=node('ul');
    for(const event of row.events){
        history.append(node('li',labels[event.state]+(event.note?' · '+event.note:'')));
    }
    const comparison=row.measurement_comparison;
    if(comparison && (comparison.estimated_unit_weight_g!=null || comparison.estimated_unit_print_seconds!=null || comparison.staff_measurement)){
        const measured=comparison.staff_measurement;
        section.append(node('h4','Estimated and verified production measurements'));
        if(comparison.estimated_batch_cost_cents!=null) section.append(node('p',
            'Frozen production estimate: '+money(comparison.estimated_batch_cost_cents)+
            ' for '+comparison.estimated_batch_quantity+' quoted items'));
        if(comparison.approved_assignment_cost_cents!=null) section.append(node('p',
            'Approved assignment expense: '+money(comparison.approved_assignment_cost_cents)+' for '+row.quantity+' items'));
        if(comparison.estimated_unit_weight_g!=null) section.append(node('p',
            'Quoted weight estimate: '+comparison.estimated_unit_weight_g+' g per item'));
        if(comparison.estimated_unit_print_seconds!=null) section.append(node('p',
            'Quoted print time: '+comparison.estimated_unit_print_seconds+' s per item'));
        if(measured?.weight_g!=null) {
            const count=measured.sample_quantity;
            section.append(node('p','Staff measured '+measured.weight_g+' g'+
                (count?' for '+count+' item(s)':' (sample size unrecorded)')));
            if(count && comparison.estimated_unit_weight_g!=null) {
                const difference=measured.weight_g/count-comparison.estimated_unit_weight_g;
                section.append(node('p','Measured weight difference: '+
                    difference.toLocaleString(undefined,{maximumFractionDigits:2,signDisplay:'exceptZero'})+' g per item'));
            }
        }
        if(measured?.production_seconds!=null) section.append(node('p',
            'Staff measured production cycle: '+measured.production_seconds+' s for the assignment'));
    }
    section.append(history,inspections(endpoint+'/assignments/'+row.id+'/inspections',row));
    section.append(invoiceLedger(endpoint+'/assignments/'+row.id+'/invoices',true));
    section.append(assignmentMessages(endpoint+'/assignments/'+row.id+'/messages',row.unread_messages));
    if(row.destination!=='collection')section.append(shipments(endpoint+'/assignments/'+row.id+'/shipments',true,load));
    if(!row.next.length&&!row.can_confirm_unproduced)return section;
    const form=node('form');
    const [stage,select]=input('Manufacturing status','select',{name:'state'});
    const estimateAllowed=['accepted','preparation','printing','post_processing','quality_check','rework','packaging'].includes(row.state);
    select.replaceChildren(...(estimateAllowed?[new Option('Keep current stage',row.state)]:[]),
        ...row.next.map(state=>new Option(labels[state],state)));
    if(row.state==='cancelled')select.replaceChildren(new Option('Confirm unproduced quantity','cancelled'));
    const [confirmation,confirmUnproduced]=input('Partner confirmed that no usable units were produced or shipped','checkbox',{
        required:row.state==='cancelled',
    });
    const updateConfirmation=()=>{
        confirmation.hidden=!(row.can_confirm_unproduced&&select.value==='cancelled');
        if(confirmation.hidden)confirmUnproduced.checked=false;
    };
    select.addEventListener('change',updateConfirmation);
    updateConfirmation();
    const [dateField,estimate]=input('Estimated completion (local time)','datetime-local',{
        value:row.estimated_completion?localDateInput(row.estimated_completion):'',
    });
    estimate.defaultValue=estimate.value;
    const [comment,note]=input('Notes (required for rework, rejection or cancellation)','textarea',{name:'note',maxLength:1000});
    form.append(stage,dateField,comment,confirmation,node('button','Update status'));
    formAction(form,async()=>{
        await api(endpoint+'/assignments/'+row.id,{method:'POST',body:{
            state:select.value,note:note.value,revision:row.revision,confirm_unproduced:confirmUnproduced.checked,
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
    await loadQueue();
    const [record,offers]=await Promise.all([api(endpoint+'/orders/'+order),api(endpoint+'/offers')]);
    if(record.items.length===0){work.append(node('p','This order has no items requiring partner production.'));return;}
    if(record.held)work.append(node('p','Manufacturing allocation is on payment hold.'));
    for(const line of record.items){
        const section=node('section');
        section.append(node('h2',line.quantity+' × '+line.name));
        section.append(node('p',line.allocated_quantity+' allocated · '+line.manufactured_quantity
            +' manufactured · '+line.shipped_quantity+' shipped · '+line.delivered_quantity+' delivered'));
        section.append(...line.assignments.map(assignmentDetail));
        const remaining=line.quantity-line.committed_quantity;
        if(record.status==='paid'&&!record.held&&remaining>0){
            const replaceable=line.assignments.filter(row=>row.can_replace&&row.quantity<=remaining);
            if(replaceable.length===0)section.append(assignmentForm(line,offers,null));
            else for(const previous of replaceable){
                const replacement=node('details');
                replacement.append(node('summary','Replace allocation for '+previous.cost.partner),
                    assignmentForm(line,offers,previous));
                section.append(replacement);
            }
            if(replaceable.length>0){
                const additional=node('details');
                additional.append(node('summary','Allocate remaining units'),assignmentForm(line,offers,null));
                section.append(additional);
            }
        }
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
loadQueue().catch(error=>{$('queue-status').textContent=error.message;});
load().catch(error=>show(error.message,true));

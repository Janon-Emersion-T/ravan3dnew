import { $, api, button, formAction, input, node, show } from '/studio/ui.js';
import { localDateInput, stages } from '/manufacturing/stages.js';
import { inspections } from '/manufacturing/inspections.js';
import { shipments } from '/manufacturing/shipments.js';
import { financeHistory, invoiceLedger } from '/manufacturing/finance.js';
import { assignmentMessages } from '/manufacturing/messages.js';
import { loadNotices } from '/account/notifications/account-notifications.js';

const root='/api/manufacturing/partner/assignments';
const destinations={ravan:'Deliver to Ravan3D',direct:'Direct delivery',collection:'Collection'};
async function download(id,format='glb'){
    const response=await fetch(root+'/'+id+'/file?format='+format,{method:'POST',cache:'no-store'});
    if(!response.ok)throw new Error('The approved model is no longer available.');
    const url=URL.createObjectURL(await response.blob());
    const link=node('a');
    link.href=url;
    link.download=format==='stl'?'approved-model-mm.stl':'approved-model.glb';
    link.click();
    setTimeout(()=>URL.revokeObjectURL(url),1000);
}
function card(assignment){
    const section=node('section');
    const label=[assignment.technology,assignment.material,assignment.color,assignment.finish].filter(Boolean).join(' · ');
    section.append(node('h2',assignment.quantity+' × '+label),node('p',stages[assignment.state]),node('p',destinations[assignment.destination]));
    section.append(node('p','Assignment '+assignment.id));
    if(assignment.estimated_completion)section.append(node('p','Estimated completion '+new Date(assignment.estimated_completion).toLocaleString()));
    if(assignment.instruction)section.append(node('p',assignment.instruction));
    if(assignment.download){
        section.append(button('Download approved GLB',()=>download(assignment.id)));
        if(assignment.stl_available)section.append(button('Download approved STL (mm)',()=>download(assignment.id,'stl')));
    }
    if(assignment.state!=='issued')section.append(inspections(root+'/'+assignment.id+'/inspections',assignment));
    section.append(invoiceLedger(root+'/'+assignment.id+'/invoices',false));
    section.append(assignmentMessages(root+'/'+assignment.id+'/messages',assignment.unread_messages));
    if(assignment.state!=='issued'&&assignment.destination!=='collection')section.append(shipments(root+'/'+assignment.id+'/shipments',false,load));
    if(assignment.state==='issued'){
        const form=node('form');
        const [wrapper,state]=input('Response','select',{name:'state'});
        state.replaceChildren(new Option('Accept assignment','accepted'),new Option('Reject assignment','rejected'));
        const [notes,note]=input('Reply to Ravan3D (required when rejecting)','textarea',{name:'note',maxLength:1000});
        form.append(wrapper,notes,node('button','Send response'));
        formAction(form,async()=>{
            await api(root+'/'+assignment.id,{method:'POST',body:{state:state.value,note:note.value}});
            await load();
            show('Response recorded.');
        });
        section.append(form);
    }
    if(assignment.can_update_estimate){
        const form=node('form');
        const [step,state]=input('Manufacturing stage','select',{name:'state'});
        state.replaceChildren(new Option('Keep current stage',assignment.state),
            ...assignment.next.map(value=>new Option(stages[value],value)));
        const [dateField,estimate]=input('Estimated completion (local time)','datetime-local',{
            value:assignment.estimated_completion?localDateInput(assignment.estimated_completion):'',
        });
        const [notes,note]=input('Progress notes','textarea',{maxLength:1000});
        const previous=estimate.value;
        form.append(step,dateField,notes,node('button','Update progress'));
        formAction(form,async()=>{
            await api(root+'/'+assignment.id+'/progress',{method:'POST',body:{
                state:state.value,note:note.value,revision:assignment.revision,
                estimated_completion:estimate.value&&estimate.value!==previous?new Date(estimate.value).toISOString():null,
            }});
            await load();
            show('Progress recorded.');
        });
        section.append(form);
    }
    return section;
}

async function load(){
    const jobs=await api(root);
    $('assignments').replaceChildren(...(jobs.length?jobs.map(card):[node('p','There are no assignments for your partner account.')]));
}
load().then(()=>{
    $('finance-history').replaceChildren(financeHistory('/api/manufacturing/partner/finance'));
}).catch(error=>show(error.message,true));


$('partner-notices').addEventListener('toggle',event=>{
    if(event.target.open)loadNotices($('partner-notification-list'),'/api/manufacturing/partner/notifications')
        .catch(error=>show(error.message,true));
});

import { $, api, button, formAction, input, node, show } from '/studio/ui.js';

const root='/api/manufacturing/partner/assignments';
const statuses={issued:'Needs response',accepted:'Accepted',printing:'Printing',quality_check:'Quality check',ready:'Ready',completed:'Completed'};
const destinations={ravan:'Deliver to Ravan3D',direct:'Direct delivery',collection:'Collection'};
async function download(id){
    const response=await fetch(root+'/'+id+'/file',{method:'POST',cache:'no-store'});
    if(!response.ok)throw new Error('The approved model is no longer available.');
    const url=URL.createObjectURL(await response.blob());
    const link=node('a');
    link.href=url;
    link.download='approved-model.glb';
    link.click();
    setTimeout(()=>URL.revokeObjectURL(url),1000);
}
function card(assignment){
    const section=node('section');
    const label=[assignment.technology,assignment.material,assignment.color,assignment.finish].filter(Boolean).join(' · ');
    section.append(node('h2',assignment.quantity+' × '+label),node('p',statuses[assignment.state]),node('p',destinations[assignment.destination]));
    section.append(node('p','Assignment '+assignment.id));
    if(assignment.instruction)section.append(node('p',assignment.instruction));
    if(assignment.download)section.append(button('Download approved GLB',()=>download(assignment.id)));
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
    return section;
}

async function load(){
    const jobs=await api(root);
    $('assignments').replaceChildren(...(jobs.length?jobs.map(card):[node('p','There are no assignments for your partner account.')]));
}
load().catch(error=>show(error.message,true));

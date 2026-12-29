import { api, button, formAction, input, link, node, show } from '/studio/ui.js';

export function inspections(base, assignment) {
    const details=node('details');
    const body=node('div');
    details.append(node('summary','Quality inspections'),body);

    function entry(record) {
        const card=node('section');
        card.append(node('h4',(record.source==='staff'?'Staff':'Partner')+
            (record.decision==='pass'?' · Passed':' · Rework requested')));
        card.append(node('p',record.notes),node('p',new Date(record.created_at).toLocaleString()));
        if(record.weight_g){
            const count=record.sample_quantity;
            const average=count?(record.weight_g/count).toLocaleString(undefined,{maximumFractionDigits:2}):'';
            card.append(node('p','Measured weight '+record.weight_g+' g'+(count?' for '+count+(count===1?' item · ':' items · ')+average+' g per item':'')));
        }
        if(record.production_seconds)card.append(node('p','Measured production duration '+record.production_seconds.toLocaleString()+' s'));
        const list=node('ul');
        for(const [index,id] of record.photos.entries()){
            const row=node('li');
            row.append(link('Download photograph '+(index+1),base+'/'+record.id+'/photos/'+id));
            list.append(row);
        }
        if(record.photos.length)card.append(list);
        if(record.can_upload&&record.photos.length<4){
            const form=node('form');
            const name='photograph';
            const [label,photo]=input('Inspection photograph','file',{name,required:true,accept:'image/jpeg,image/png'});
            form.append(label,node('button','Upload photograph'));
            let key=crypto.randomUUID();
            photo.addEventListener('change',()=>{key=crypto.randomUUID();});
            formAction(form,async()=>{
                const file=photo.files[0];
                await api(base+'/'+record.id+'/photos/'+key,{method:'PUT',file:{name:'inspection',bytes:file}});
                await load();
                show('Inspection photograph saved.');
            });
            card.append(form);
        }
        return card;
    }

    async function load(){
        const records=await api(base);
        body.replaceChildren(...records.map(entry));
        if(!records.length)body.append(node('p','No inspections have been recorded.'));
        if(assignment.state!=='quality_check')return;

        const form=node('form');
        const [result,decision]=input('Inspection result','select');
        decision.replaceChildren(new Option('Passed','pass'),new Option('Rework needed','rework'));
        const [remarks,notes]=input('Inspection notes','textarea',{required:true,maxLength:1500});
        const [measured,weight]=input('Measured sample weight in grams (optional)','number',{min:1,max:1000000,step:1});
        const [sample,count]=input('Items in the weighed sample (optional)','number',{min:1,step:1});
        const [duration,seconds]=input('Measured production duration for this cycle in seconds (optional)','number',{min:1,max:31536000,step:1});
        form.append(result,remarks,measured,sample,duration,node('button','Record inspection'));
        let id=crypto.randomUUID();
        form.addEventListener('input',()=>{id=crypto.randomUUID();});
        formAction(form,async()=>{
            await api(base,{method:'POST',body:{id,decision:decision.value,notes:notes.value,
                weight_g:weight.value?Number(weight.value):null,sample_quantity:count.value?Number(count.value):null,
                production_seconds:seconds.value?Number(seconds.value):null}});
            await load();
            show('Quality inspection saved.');
        });
        body.append(form);
    }

    details.addEventListener('toggle',()=>{
        if(details.open)load().catch(error=>body.replaceChildren(node('p',error.message),button('Try again',load)));
    });
    return details;
}

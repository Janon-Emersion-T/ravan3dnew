import { $, api, button, formAction, input, link, node, show } from '/studio/ui.js';

const root='/api/studio/designer/assignments';
const labels={professional_instructions:'Design instructions'};
let page=1;
let selection;
const readable=name=>labels[name]??name.replaceAll('_',' ').replace(/^./,value=>value.toUpperCase());

async function list(){
    const result=await api(root+'?page='+page);
    $('signin').hidden=true;
    $('logout').hidden=false;
    $('assignments').replaceChildren(...result.items.map(item=>button(
        item.title+' ('+(item.completed?'Completed':readable(item.state))+')',()=>open(item.id)
    )));
    $('assignment-pages').replaceChildren(
        ...(page>1?[button('Previous',()=>{page--;return list();})]:[]),
        ...(result.has_more?[button('Next',()=>{page++;return list();})]:[])
    );
    show(result.items.length?'':'No design requests are assigned to you.');
}

async function open(id){
    selection=id;
    const panel=$('assignment');
    panel.replaceChildren(node('p','Loading request...'));
    const endpoint=root+'/'+id;
    let assignment;
    try{
        assignment=await api(endpoint);
    }catch(error){
        if(selection===id)panel.replaceChildren();
        if(error.status===404)await list();
        throw error;
    }
    if(selection!==id)return;
    const {title,state,requirements,revisions,completed}=assignment;
    const fields=node('dl');
    for(const [key,value] of Object.entries(requirements)){
        fields.append(node('dt',readable(key)),node('dd',String(value)));
    }
    panel.replaceChildren(node('h2',title),node('p',completed?'Completed':readable(state)),
        node('p',assignment.allowance.remaining+' additional revisions available'),fields);
    const assets=node('ul');
    for(const [available,asset,label] of [[assignment.has_source,'source','Download shared source model'],
        [assignment.has_reference,'reference','Download shared reference image']]){
        if(!available)continue;
        const row=node('li');
        row.append(link(label,endpoint+'/assets/'+asset));
        assets.append(row);
    }
    if(assets.childElementCount)panel.append(assets);
    for(const revision of revisions){
        const row=node('article');
        row.append(node('h3','Revision '+revision.number+(revision.final_candidate?' (Final candidate)':'')),
            node('p',revision.note),node('p',revision.decision?readable(revision.decision):'Awaiting customer feedback'),
            link('Download revision '+revision.number,endpoint+'/assets/'+revision.id));
        if(revision.feedback)row.append(node('p',revision.feedback));
        panel.append(row);
    }
    if(revisions.length&&assignment.allowance.remaining===0){
        panel.append(node('p','Ask Studio staff to arrange more revisions before uploading.'));
        return;
    }
    if(completed||(revisions[0]?.final_candidate&&revisions[0]?.decision==='approved'))return;
    const form=node('form');
    const [fileLabel,file]=input('Model file','file',{required:true,accept:'.glb,.gltf,.stl,.obj,.3mf'});
    const [noteLabel,note]=input('Revision description and response to feedback','textarea',{required:true,maxLength:1200,rows:3});
    const [finalLabel,final]=input('Submit as final candidate','checkbox');
    const submit=node('button','Upload and share revision');
    submit.type='submit';
    form.append(fileLabel,noteLabel,finalLabel,submit);
    formAction(form,async()=>{
        const query=new URLSearchParams({
            assignment_token:assignment.assignment_token,final_candidate:String(final.checked)
        });
        if(revisions[0])query.set('previous',revisions[0].id);
        const model=file.files[0];
        const description=new TextEncoder().encode(note.value.trim());
        if(!description.length||description.length>1200)throw new Error('Enter a revision description up to 1,200 UTF-8 bytes.');
        const response=await fetch(endpoint+'/revisions?'+query,{
            method:'PUT',cache:'no-store',body:model,headers:{
                'Content-Type':'application/octet-stream','X-File-Name':model.name,
                'X-Revision-Note':btoa(String.fromCharCode(...description))
            }
        });
        if(!response.ok){
            const result=await response.json().catch(()=>({}));
            if(response.status===404||response.status===409)await open(id);
            throw new Error(result.error??'The revision could not be shared.');
        }
        await open(id);
        show('Revision shared with the customer.');
    });
    panel.append(form);
}

$('logout').addEventListener('click',async()=>{
    const response=await fetch('/api/auth/logout',{method:'POST'});
    if(response.ok)location.replace('/admin/login/?next=%2Fadmin%2Fstudio%2Fdesigner%2F');
    else show('Sign out failed. Try again.',true);
});
list().catch(error=>{
    $('signin').hidden=error.status!==401;
    show(error.status===401?'Sign in with a Studio Designer account to view assignments.':error.message,true);
});

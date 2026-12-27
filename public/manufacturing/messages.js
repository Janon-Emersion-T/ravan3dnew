import { api, button, formAction, input, node, show } from '/studio/ui.js';

export function assignmentMessages(base, unread) {
    const details=node('details');
    const summary=node('summary',unread?'Messages ('+unread+' unread)':'Messages');
    const notes=node('div');
    const history=node('ul');
    const earlier=button('Load earlier messages',async()=>{
        const rows=await api(base+'?before='+oldest);
        prepend(rows);
    });
    const send=node('form');
    const [label,body]=input('Message','textarea',{maxLength:2000,required:true});
    send.append(label,node('button','Send message'));
    details.append(summary,notes,earlier,history,send);
    let oldest;
    let id=crypto.randomUUID();

    function line(message){
        const item=node('li');
        const who=message.side==='staff'?'Ravan3D':'Printing partner';
        item.append(node('strong',who+' · '+new Date(message.created_at).toLocaleString()),node('p',message.body));
        return item;
    }

    function prepend(rows){
        if(rows.length)oldest=rows[0].sequence;
        earlier.hidden=rows.length<50;
        history.prepend(...rows.map(line));
    }

    async function load(){
        const messages=await api(base);
        notes.replaceChildren(...(messages.length?[]:[node('p','No messages yet.')]));
        history.replaceChildren();
        prepend(messages);
        if(messages.length)await api(base+'/read',{method:'POST',body:{through:messages.at(-1).sequence}});
        summary.textContent='Messages';
    }

    body.addEventListener('input',()=>{id=crypto.randomUUID();});
    formAction(send,async()=>{
        await api(base,{method:'POST',body:{id,body:body.value}});
        send.reset();
        id=crypto.randomUUID();
        await load();
        show('Assignment message sent.');
    });
    earlier.hidden=true;
    details.addEventListener('toggle',()=>{
        if(details.open)load().catch(error=>notes.replaceChildren(node('p',error.message),button('Try again',load)));
    });
    return details;
}

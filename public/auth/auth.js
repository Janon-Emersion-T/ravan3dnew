const form=document.querySelector('form');const message=document.querySelector('#message');const token=location.hash.slice(1);if(token)history.replaceState(null,'',location.pathname);form.addEventListener('submit',async e=>{e.preventDefault();const button=form.querySelector('button');button.disabled=true;try{const data=Object.fromEntries(new FormData(form));const endpoint=form.dataset.endpoint;if(['reset','verify'].includes(endpoint))data.token=token;const r=await fetch('/api/auth/'+endpoint,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data)});if(!r.ok){const body=await r.json().catch(()=>({}));throw new Error(body.error||'Request failed');}message.textContent=['forgot','resend','register'].includes(endpoint)?'If eligible, check your email.':'Success.';if (endpoint === 'login') {
    const next = new URLSearchParams(location.search).get('next');
    let target = '/account/';
    if (next) {
        try {
            const parsed = new URL(next, location.origin);
            if (parsed.origin === location.origin && ['/shop/', '/studio/'].includes(parsed.pathname)) {
                target = parsed.pathname + parsed.search;
            }
        } catch {
            // Use the account page when the requested return URL is invalid.
        }
    }
    location.assign(target);
}}catch(err){message.textContent=err.message;}finally{button.disabled=false;}});
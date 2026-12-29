(() => {
    "use strict";

    const loginTab = document.getElementById("login-tab");
    const registerTab = document.getElementById("register-tab");
    const loginPanel = document.getElementById("login-panel");
    const registerPanel = document.getElementById("rv-registration");
    const heading = document.getElementById("auth-heading");
    const description = document.getElementById("auth-description");

    function showRegistration(register) {
        loginPanel.hidden = register;
        registerPanel.hidden = !register;

        loginTab.setAttribute("aria-pressed", String(!register));
        registerTab.setAttribute("aria-pressed", String(register));

        heading.textContent = register ? "Start creating." : "Welcome back.";
        description.textContent = register
            ? "Create your Ravan3D account and bring your ideas to life."
            : "Sign in to continue creating.";
    }

    loginTab.addEventListener("click", () => showRegistration(false));
    registerTab.addEventListener("click", () => showRegistration(true));

    const params = new URLSearchParams(location.search);
    showRegistration(params.get("mode") === "register");

    document.querySelectorAll("[data-password]").forEach(button => {
        button.addEventListener("click", () => {
            const input = document.getElementById(button.dataset.password);
            const visible = input.type === "password";

            input.type = visible ? "text" : "password";
            button.textContent = visible ? "Hide" : "Show";
            button.setAttribute("aria-label",
                visible ? "Hide password" : "Show password");
        });
    });

    const password = document.getElementById("register-password");
    const bar = document.getElementById("strength-bar");
    const label = document.getElementById("strength-label");

    function updateStrength() {
        const value = password.value;

        if (!value) {
            bar.style.width = "0";
            label.textContent = "Use at least 12 characters.";
            return;
        }

        if (value.length < 12) {
            bar.style.width = "20%";
            bar.style.background = "#fb7185";
            label.textContent = "At least 12 characters required.";
            return;
        }

        let score = 1;

        if (value.length >= 16) score++;
        if (/[a-z]/.test(value) && /[A-Z]/.test(value)) score++;
        if (/\d/.test(value)) score++;
        if (/[^a-zA-Z0-9]/.test(value)) score++;

        bar.style.width = `${score * 20}%`;
        bar.style.background = score >= 4 ? "#34d399" : "#fbbf24";

        label.textContent = score >= 4
            ? "Good password variety."
            : "Consider a longer, unique password.";
    }

    password.addEventListener("input", updateStrength);

    document.getElementById("rv-register-form")
        .addEventListener("reset", () => setTimeout(updateStrength, 0));

    updateStrength();
})();

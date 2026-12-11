document.getElementById("button-delete")?.addEventListener("click", (e) => {
  e.preventDefault();
  const eventId = document
    .getElementById("button-delete")
    .getAttribute("event-id");
  const result = window.confirm("Are you sure you want to delete this event?");
  if (result) {
    fetch(`/events/${eventId}`, { method: "DELETE" })
      .then((response) => {
        if (response.status === 200) {
          window.location = "/events";
        } else {
          console.error(response);
          window.alert(`Something went wrong; got status ${response.status}`);
        }
      })
      .catch((error) => {
        console.error(error);
        window.alert(`Something went wrong: ${error}`);
      });
  }
});

document.querySelectorAll(".btn-position-add").forEach((button) => {
  button.addEventListener("click", () => {
    document.getElementById("new-position-category").value =
      button.getAttribute("category");
    document.getElementById("modalAddPosition").showModal();
  });
});

// select the option with this value, or the first ("nobody") option if there isn't one
function selectValue(select, value) {
  select.value = value;
  if (select.selectedIndex === -1) {
    select.selectedIndex = 0;
  }
}

// in the controller pickers, the last dropdown or CID field touched wins
document.querySelectorAll(".controller-picker").forEach((picker) => {
  const fields = picker.querySelectorAll("select, input");
  fields.forEach((field) => {
    const type = field.tagName === "SELECT" ? "change" : "input";
    field.addEventListener(type, () => {
      fields.forEach((other) => {
        if (other !== field) {
          other.value = other.tagName === "SELECT" ? "0" : "";
        }
      });
    });
  });
});

document.querySelectorAll(".btn-position-set").forEach((button) => {
  button.addEventListener("click", () => {
    document.getElementById("set-position-id").value =
      button.getAttribute("position_id");
    // start each assignment fresh
    document.getElementById("set-position-signup").value = "0";
    document.getElementById("set-position-controller").value = "0";
    document.getElementById("controller_cid").value = "";
    document.getElementById("modalSetPosition").showModal();
  });
});

document
  .getElementById("btn-cic-position-add")
  ?.addEventListener("click", () => {
    document.getElementById("modalAddCicPosition").showModal();
  });

document.querySelectorAll(".btn-cic-position-set").forEach((button) => {
  button.addEventListener("click", () => {
    document.getElementById("set-cic-position-id").value =
      button.getAttribute("position_id");
    const controllerId = button.getAttribute("controller_id");
    selectValue(document.getElementById("cic-signup"), controllerId);
    selectValue(document.getElementById("cic-controller"), controllerId);
    document.getElementById("modalSetCicPosition").showModal();
  });
});

// can't nest forms in HTML
document
  .getElementById("btn-modal-register-unregister")
  ?.addEventListener("click", (e) => {
    e.preventDefault();
    const eventId = e.target.getAttribute("event-id");
    const result = window.confirm(
      "Are you sure you want to remove yourself from this event?",
    );
    if (result) {
      fetch(`/events/${eventId}/unregister`, { method: "POST" })
        .then((response) => {
          window.location.reload();
        })
        .catch((error) => {
          console.error(error);
          window.alert(`Something went wrong: ${error}`);
        });
    }
  });

// have to do it this way so the forms don't submit
document
  .getElementById("btn-modal-edit-close")
  .addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalEditForm").close();
  });

document
  .getElementById("btn-modal-register-close")
  .addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalRegisterForm").close();
  });

document
  .getElementById("btn-modal-add-position-close")
  .addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalAddPosition").close();
    document.getElementById("new-position-category").value = "";
  });

document
  .getElementById("btn-modal-set-position-close")
  .addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalSetPosition").close();
    document.getElementById("set-position-id").value = "";
  });

document
  .getElementById("btn-modal-add-cic-position-close")
  ?.addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalAddCicPosition").close();
    document.getElementById("cic-category").value = "";
  });

document
  .getElementById("btn-modal-set-cic-position-close")
  ?.addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalSetCicPosition").close();
    document.getElementById("set-cic-position-id").value = "";
    document.getElementById("cic-signup").value = "0";
    document.getElementById("cic-controller").value = "0";
  });

// staff sign-ups table: show or hide withdrawn controllers, remembered per browser
const withdrawnToggle = document.getElementById("btn-toggle-withdrawn");
if (withdrawnToggle) {
  const storageKey = "vzdv-events-hide-withdrawn";
  const setHidden = (hidden) => {
    document
      .getElementById("signups-table")
      .classList.toggle("hide-withdrawn", hidden);
    withdrawnToggle.querySelector("i").className = hidden
      ? "bi bi-eye"
      : "bi bi-eye-slash";
    withdrawnToggle.querySelector("span").textContent = hidden
      ? "Show withdrawn"
      : "Hide withdrawn";
  };
  let hidden = false;
  try {
    hidden = localStorage.getItem(storageKey) === "1";
  } catch {}
  setHidden(hidden);
  withdrawnToggle.addEventListener("click", () => {
    hidden = !hidden;
    setHidden(hidden);
    try {
      localStorage.setItem(storageKey, hidden ? "1" : "0");
    } catch {}
  });
}

document
  .getElementById("btn-modal-no-show-close")
  .addEventListener("click", (e) => {
    e.preventDefault();
    document.getElementById("modalNoShow").close();
  });

document
  .getElementById("modalAddPosition")
  .querySelectorAll('input[type="text"]')
  .forEach((input) => {
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        document
          .getElementById("modalAddPosition")
          .querySelector("form")
          .submit();
      }
    });
  });

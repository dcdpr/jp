//! `/`: review list (showing files, latest version, comment counts, checkout,
//! and active pass) and form to start a new review in any workspace checkout.

use jp_review_api::{CheckoutListing, ListedCheckout, Listing, NewReview, State, Summary};
use leptos_dom::helpers::event_target_value;
use reactive_graph::{prelude::*, signal::RwSignal, spawn_local};
use tachys::{
    html::{
        element::{
            button, div, form, h1, h2, header, input, label, li, main, option, p, section, select,
            span, textarea, ul,
        },
        event as ev,
    },
    prelude::*,
};
use web_sys::SubmitEvent;

use crate::{
    client,
    dom::{Nav, keep_polling, link},
    route::{ReviewView, Route},
    text,
    widget::{self, Tone},
};

/// The classes of a line of small print under a review's title.
const META: &str = "mt-0.5 flex flex-wrap gap-x-3 gap-y-0.5 text-xs text-muted wrap-anywhere";

/// The review list, which notes the workspace each answer names in `seen`.
pub(crate) fn page(nav: Nav, seen: RwSignal<Option<String>>) -> impl RenderHtml {
    let listing = RwSignal::new(None::<Result<Listing, String>>);
    let checkouts = RwSignal::new(Vec::<ListedCheckout>::new());
    follow(listing, checkouts, seen);

    main().child((
        header().class(widget::BAR).child((
            span().class(widget::HOME).child("jp"),
            h1().class(widget::TITLE).child(move || {
                seen.get()
                    .map_or_else(|| "Reviews".to_owned(), |name| format!("Reviews of {name}"))
            }),
        )),
        div().class(widget::COLUMN).child((
            start(nav, checkouts),
            section()
                .class("mt-6")
                .child(move || listing.with(|listing| reviews(nav, listing.as_ref()))),
        )),
    ))
}

/// Poll the review list into `listing` and available checkouts into `checkouts`
/// while the page is mounted, polling faster when any review has a running
/// pass.
///
/// Leaves `checkouts` unchanged if the server fails to list checkouts.
fn follow(
    listing: RwSignal<Option<Result<Listing, String>>>,
    checkouts: RwSignal<Vec<ListedCheckout>>,
    seen: RwSignal<Option<String>>,
) {
    keep_polling(
        move || {
            listing.with_untracked(|listing| {
                matches!(listing, Some(Ok(listing))
                    if listing.reviews.iter().any(|review| review.running.is_some()))
            })
        },
        RwSignal::new(0),
        move || async move {
            let answer = client::get::<Listing>(&client::list_url()).await;
            if let Ok(listing) = &answer {
                seen.set(Some(listing.workspace.clone()));
            }
            listing.set(Some(answer));

            let listed = client::get::<CheckoutListing>(&client::checkouts_url()).await;
            // Update only when the list changed so re-rendering the `<select>`
            // does not close an open dropdown. The page may have unmounted
            // while the request was in flight.
            if let Ok(CheckoutListing { checkouts: now }) = listed
                && checkouts.try_with_untracked(|known| *known != now) == Some(true)
            {
                checkouts.set(now);
            }
        },
    );
}

/// The reviews, newest first, and those that can't be read.
fn reviews(nav: Nav, listing: Option<&Result<Listing, String>>) -> AnyView {
    let listing = match listing {
        None => return p().class(widget::NOTE).child("Loading…").into_any(),
        Some(Err(error)) => return p().class(widget::ERROR).child(error.clone()).into_any(),
        Some(Ok(listing)) => listing,
    };
    if listing.reviews.is_empty() && listing.unreadable.is_empty() {
        return p()
            .class(widget::NOTE)
            .child("No reviews yet. Start one above, or with `jp review start`.")
            .into_any();
    }

    let unreadable = listing
        .unreadable
        .iter()
        .map(|unreadable| {
            p().class(format!("{} mt-2", widget::ERROR)).child(format!(
                "{} can't be read: {}",
                unreadable.id, unreadable.error
            ))
        })
        .collect::<Vec<_>>();

    (
        ul().class("grid gap-2").child(
            listing
                .reviews
                .iter()
                .rev()
                .map(|summary| item(nav, summary))
                .collect::<Vec<_>>(),
        ),
        unreadable,
    )
        .into_any()
}

/// A review in the list, newest first.
fn item(nav: Nav, summary: &Summary) -> impl RenderHtml {
    let head = &summary.head;
    let class = match head.status {
        State::Open => "rounded-lg border border-line bg-surface px-3 py-2.5",
        State::Closed => "rounded-lg border border-line bg-surface px-3 py-2.5 opacity-70",
    };

    li().class(class).child((
        link(
            nav,
            Route::Review(ReviewView::of(&head.id)),
            "inline-flex items-center font-semibold wrap-anywhere hover:underline \
             pointer-coarse:min-h-11",
            head.title.clone(),
        ),
        div().class(META).child((
            span().class("font-mono").child(head.id.clone()),
            span().child(format!("version {}", summary.latest)),
            span().child(text::counts(&summary.comments)),
            summary
                .checkout
                .clone()
                .map(|checkout| span().child(format!("in {checkout}"))),
            summary.running.map(|pass| {
                span()
                    .class("font-medium text-accent")
                    .child(format!("Pass {pass} running"))
            }),
            (head.status == State::Closed).then(|| span().child("closed")),
        )),
        div().class(META).child(head.files.join(", ")),
    ))
}

/// Render the form for starting a new review and navigating to it.
///
/// When the workspace has multiple checkouts, targets the selected checkout;
/// otherwise defaults to the server's checkout.
fn start(nav: Nav, checkouts: RwSignal<Vec<ListedCheckout>>) -> impl RenderHtml {
    let files = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let checkout = RwSignal::new(None::<String>);
    let refused = RwSignal::new(None::<String>);
    let sending = RwSignal::new(false);

    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let request = NewReview {
            files: paths(&files.get_untracked()),
            title: Some(title.get_untracked()).filter(|title| !title.trim().is_empty()),
            checkout: checkouts.with_untracked(|listed| {
                selected_checkout(listed, checkout.get_untracked().as_deref())
            }),
        };
        if request.files.is_empty() {
            refused.set(Some("Name a file to review.".to_owned()));
            return;
        }

        send(nav, request, refused, sending);
    };

    section().child(
        form()
            .class("grid gap-3 rounded-lg border border-line p-3")
            .on(ev::submit, submit)
            .child((
                h2().class("text-sm font-semibold").child("Start a review"),
                move || checkout_field(&checkouts.get(), checkout),
                files_field(files),
                title_field(title),
                div().child(
                    button()
                        .attr("type", "submit")
                        .class(widget::button_class(Tone::Primary))
                        .prop("disabled", move || sending.get())
                        .child("Start"),
                ),
                move || {
                    refused
                        .get()
                        .map(|error| p().class(widget::ERROR).child(error))
                },
            )),
    )
}

/// Return `chosen` if it is still present in `checkouts`, or `None` to fall
/// back to the server's checkout.
fn selected_checkout(checkouts: &[ListedCheckout], chosen: Option<&str>) -> Option<String> {
    let chosen = chosen?;

    checkouts
        .iter()
        .any(|listed| listed.key == chosen)
        .then(|| chosen.to_owned())
}

/// Render the checkout `<select>` field when multiple checkouts are available.
fn checkout_field(
    checkouts: &[ListedCheckout],
    checkout: RwSignal<Option<String>>,
) -> Option<impl RenderHtml + use<>> {
    if checkouts.len() < 2 {
        return None;
    }
    let current = selected_checkout(checkouts, checkout.get_untracked().as_deref());
    let options = checkouts
        .iter()
        .map(|listed| {
            let selected = match &current {
                Some(key) => *key == listed.key,
                None => listed.here,
            };
            option()
                .attr("value", listed.key.clone())
                .attr("selected", selected)
                .child(text::checkout_choice(listed))
        })
        .collect::<Vec<_>>();

    Some(
        label().class(widget::FIELD).child((
            span().child("Checkout"),
            select()
                .class(widget::INPUT)
                .on(ev::change, move |event| {
                    checkout.set(Some(event_target_value(&event)));
                })
                .child(options),
        )),
    )
}

/// The field the files to review are named in, which writes `files`.
fn files_field(files: RwSignal<String>) -> impl RenderHtml {
    label().class(widget::FIELD).child((
        span().child("Files, one per line, relative to the checkout root"),
        textarea()
            .class(format!("{} font-mono", widget::INPUT))
            .attr("rows", "2")
            .attr("placeholder", "docs/notes.md")
            .attr("autocapitalize", "off")
            .attr("spellcheck", "false")
            .prop("value", move || files.get())
            .on(ev::input, move |event| {
                files.set(event_target_value(&event));
            }),
    ))
}

/// The field the review's title is given in, which writes `title`.
fn title_field(title: RwSignal<String>) -> impl RenderHtml {
    label().class(widget::FIELD).child((
        span().child("Title (its files when left empty)"),
        input()
            .class(widget::INPUT)
            .attr("type", "text")
            .prop("value", move || title.get())
            .on(ev::input, move |event| {
                title.set(event_target_value(&event));
            }),
    ))
}

/// Start the review `request` asks for, and open it; why the server refused it
/// goes in `refused`, and `sending` holds while the request is out.
fn send(nav: Nav, request: NewReview, refused: RwSignal<Option<String>>, sending: RwSignal<bool>) {
    sending.set(true);
    spawn_local(async move {
        match client::post::<Summary>(&client::list_url(), &request).await {
            Ok(summary) => nav.go(Route::Review(ReviewView::of(&summary.head.id))),
            Err(error) => refused.set(Some(error)),
        }
        sending.set(false);
    });
}

/// The paths `text` names, one per line or separated by commas.
fn paths(text: &str) -> Vec<String> {
    text.split(['\n', ','])
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;

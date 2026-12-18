//! Guide: giving tools and hooks per-request values with the run context.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use std::sync::Arc;

use agent::{Agent, Approval, Tool, ToolCx, tool};

/// Who the request is for. The model never sees it.
struct User {
    id: u64,
    can_refund: bool,
}

/// Shared by every run, for example a connection pool.
struct Orders {
    shop: String,
}

/// List the signed-in user's recent orders
#[tool]
async fn recent_orders(cx: ToolCx) -> agent::Result<String> {
    let user = cx.context().require::<User>()?; // an error result if the run has no `User`
    let orders = cx.context().require::<Arc<Orders>>()?;
    Ok(format!(
        "{}: orders of user {}: #1001, #1002",
        orders.shop, user.id
    ))
}

/// Refund an order
#[tool]
async fn refund(order: String) -> String {
    format!("refunded {order}")
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("anthropic/claude-sonnet-5-5")?)
        .context(Arc::new(Orders {
            shop: "Acme".into(),
        })) // every run
        .tool(RecentOrdersTool)
        .tool(RefundTool.needs_approval())
        // Hooks receive the same context: here, only some users may refund.
        .approve(|_call, cx| async move {
            match cx.get::<User>() {
                Some(user) if user.can_refund => Approval::Allow,
                _ => Approval::deny("this user cannot refund orders"),
            }
        });

    // Each request brings its own user; one `Agent` serves them all, concurrently.
    let request = agent.prompt("Refund my last order.").context(User {
        id: 42,
        can_refund: false,
    });
    println!("{}", request.await?.text());
    Ok(())
}

use anser_sdk::{Client, Controls, InteractionStatus, Question};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::new(
        &std::env::var("ANSER_URL")?,
        &std::env::var("ANSER_API_KEY")?,
    )?;
    let recipient = std::env::var("ANSER_RECIPIENT")?;
    let mut question = Question::new(
        "Deploy preview?",
        Controls::Mcd(":::buttons\n- [Approve](yes)\n- [Defer](no)\n:::".into()),
    );
    question.request_key = Some(std::env::var("ANSER_IDEMPOTENCY_KEY")?);
    let mut item = client.ask(&recipient, &question, None, 0).await?;
    println!("{} {:?}", item.id, item.status);
    while item.status == InteractionStatus::Pending {
        item = client.interaction(&item.id, 20).await?;
    }
    println!("{:?}", item.status);
    Ok(())
}

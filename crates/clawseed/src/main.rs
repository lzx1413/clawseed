//! ClawSeed — Android AI agent framework.

use anyhow::Context as _;
use clap::Parser;

#[derive(Parser)]
#[command(name = "clawseed", version, about = "ClawSeed AI agent framework")]
enum Cli {
    /// Start the HTTP/WebSocket gateway
    Gateway {
        /// Host to bind to (overrides config; default: config gateway.host)
        #[arg(long)]
        host: Option<String>,
        /// Port to listen on (overrides config)
        #[arg(long)]
        port: Option<u16>,
    },
    /// Start a local interactive chat session
    Chat {
        /// Override model name from config
        #[arg(long)]
        model: Option<String>,
        /// Override temperature (0.0 - 2.0)
        #[arg(long)]
        temperature: Option<f64>,
        /// Override system prompt
        #[arg(long)]
        system_prompt: Option<String>,
    },
    /// Serve Agent Client Protocol (ACP) over stdio
    #[cfg(feature = "acp")]
    Acp {
        /// Path to the configuration file
        #[arg(long)]
        config: Option<std::path::PathBuf>,
        /// Enable redacted debug diagnostics on stderr
        #[arg(long)]
        debug: bool,
    },
    /// Serve Agent2Agent (A2A) protocol over HTTP
    #[cfg(feature = "a2a")]
    A2aServe {
        /// Path to the configuration file
        #[arg(long)]
        config: Option<std::path::PathBuf>,
        /// Bind host (default: 127.0.0.1)
        #[arg(long)]
        host: Option<String>,
        /// Bind port (default: 18080)
        #[arg(long)]
        port: Option<u16>,
        /// Public A2A interface URL advertised in the Agent Card
        #[arg(long)]
        public_url: Option<String>,
        /// Environment variable holding an optional bearer token for /a2a
        #[arg(long)]
        token_env: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    let cli = Cli::parse();
    match cli {
        Cli::Gateway { host, port } => {
            let config =
                clawseed_config::load_config().context("failed to load gateway configuration")?;
            // CLI flag > config file (incl. CLAWSEED_GATEWAY_HOST env override).
            let host = host.unwrap_or_else(|| config.gateway.host.clone());
            let port = port.unwrap_or(config.gateway.port);
            tracing::info!("Starting ClawSeed gateway on {host}:{port}...");
            clawseed_gateway::run_gateway(&host, port, config, None)
                .await
                .context("gateway startup failed")?;
        }
        Cli::Chat {
            model,
            temperature,
            system_prompt,
        } => {
            run_chat(model, temperature, system_prompt).await?;
        }
        #[cfg(feature = "acp")]
        Cli::Acp { config, debug } => {
            let config = match config {
                Some(path) => clawseed_config::load_config_from(&path)
                    .with_context(|| format!("failed to load configuration {}", path.display()))?,
                None => {
                    clawseed_config::load_config().context("failed to load ACP configuration")?
                }
            };
            clawseed_acp::run_stdio(config, clawseed_acp::AcpOptions { debug })
                .await
                .context("ACP startup failed")?;
        }
        #[cfg(feature = "a2a")]
        Cli::A2aServe {
            config,
            host,
            port,
            public_url,
            token_env,
        } => {
            let config = match config {
                Some(path) => clawseed_config::load_config_from(&path)
                    .with_context(|| format!("failed to load configuration {}", path.display()))?,
                None => {
                    clawseed_config::load_config().context("failed to load A2A configuration")?
                }
            };
            clawseed_gateway::a2a_server::run_server(
                config,
                clawseed_gateway::a2a_server::A2aServerOptions {
                    host: host.unwrap_or_else(|| "127.0.0.1".into()),
                    port: port.unwrap_or(18080),
                    public_url,
                    token_env,
                },
            )
            .await
            .context("A2A server failed")?;
        }
    }
    Ok(())
}

async fn run_chat(
    model: Option<String>,
    temperature: Option<f64>,
    system_prompt: Option<String>,
) -> anyhow::Result<()> {
    use clawseed_agent::agent::{Agent, TurnEvent};
    use std::io::Write;

    let mut config = clawseed_config::load_config()?;

    if let Some(ref m) = model
        && let Some(fallback) = config.providers.fallback.as_ref()
        && let Some(entry) = config.providers.models.get_mut(fallback)
    {
        entry.model = Some(m.clone());
    }
    if let Some(t) = temperature {
        config.agent.temperature = Some(t);
    }
    if let Some(ref sp) = system_prompt {
        config.agent.system_prompt = Some(sp.clone());
    }

    let mut agent = Agent::from_config(&config).await?;
    let cli_session_id = uuid::Uuid::new_v4().to_string();
    agent.set_user_context(Some(clawseed_api::user_profile::UserContext {
        user_id: clawseed_api::knowledge::LOCAL_OWNER_USER_ID.into(),
        session_id: Some(cli_session_id),
        persona_id: None,
    }));

    let fallback_name = config.providers.fallback.as_deref().unwrap_or("unknown");
    let model_name = config
        .providers
        .fallback_provider()
        .and_then(|p| p.model.as_deref())
        .unwrap_or("default");
    println!("ClawSeed Chat (provider: {fallback_name}, model: {model_name})");
    println!("Type 'exit' or 'quit' to end the session.\n");

    let mut rl = rustyline::DefaultEditor::new()?;

    loop {
        let readline = rl.readline("You> ");
        let input = match readline {
            Ok(line) => line,
            Err(
                rustyline::error::ReadlineError::Interrupted | rustyline::error::ReadlineError::Eof,
            ) => break,
            Err(e) => return Err(e.into()),
        };

        let trimmed = input.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "exit" || trimmed == "quit" {
            break;
        }

        let _ = rl.add_history_entry(&input);

        let (tx, mut rx) = tokio::sync::mpsc::channel::<TurnEvent>(256);

        let printer = tokio::spawn(async move {
            let mut stdout = std::io::stdout();
            let mut in_thinking = false;
            while let Some(event) = rx.recv().await {
                match event {
                    TurnEvent::Chunk { delta } => {
                        if in_thinking {
                            print!("\x1b[0m");
                            in_thinking = false;
                        }
                        print!("{delta}");
                        let _ = stdout.flush();
                    }
                    TurnEvent::Thinking { delta } => {
                        if !in_thinking {
                            print!("\x1b[2m");
                            in_thinking = true;
                        }
                        print!("{delta}");
                        let _ = stdout.flush();
                    }
                    TurnEvent::ToolCall { name, args, .. } => {
                        if in_thinking {
                            print!("\x1b[0m");
                            in_thinking = false;
                        }
                        println!("\n\x1b[36m[tool: {name}]\x1b[0m {args}");
                    }
                    TurnEvent::ToolResult { name, output, .. } => {
                        let preview = if output.len() > 200 {
                            format!("{}...", &output[..200])
                        } else {
                            output
                        };
                        println!("\x1b[32m[result: {name}]\x1b[0m {preview}");
                    }
                    TurnEvent::ContextCompactionStarted {
                        before_tokens,
                        total_chunks,
                        ..
                    } => {
                        println!(
                            "\n\x1b[33m[context compaction started: ~{before_tokens} tokens, {total_chunks} chunks]\x1b[0m"
                        );
                    }
                    TurnEvent::ContextCompactionProgress {
                        completed_chunks,
                        total_chunks,
                        stage,
                    } => {
                        println!(
                            "\x1b[33m[context compaction {stage}: {completed_chunks}/{total_chunks}]\x1b[0m"
                        );
                    }
                    TurnEvent::ContextCompactionCompleted {
                        before_tokens,
                        after_tokens,
                        ..
                    } => {
                        println!(
                            "\x1b[33m[context compaction complete: {before_tokens} -> {after_tokens} tokens]\x1b[0m"
                        );
                    }
                    TurnEvent::ContextCompactionFailed { message, .. } => {
                        println!("\x1b[31m[context compaction skipped: {message}]\x1b[0m");
                    }
                    TurnEvent::DebugPrompt { .. }
                    | TurnEvent::Metrics(_)
                    | TurnEvent::ChunkReset => {}
                }
            }
            if in_thinking {
                print!("\x1b[0m");
            }
        });

        agent.set_turn_id(Some(uuid::Uuid::new_v4().to_string()));
        match agent.turn_streamed(trimmed, tx, None, false).await {
            Ok(_) => {}
            Err(e) => {
                eprintln!("\n\x1b[31mError: {e}\x1b[0m");
            }
        }
        agent.set_turn_id(None);

        printer.await?;
        println!("\n");
    }

    println!("Bye!");
    Ok(())
}

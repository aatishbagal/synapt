//! Local HTTP IPC surface for SynaptClip integration: the loopback server
//! (health, peers, clip send) and the outbound clip-delivery webhook.
pub mod clip_client;
pub mod server;
pub mod webhook;

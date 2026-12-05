use super::tls;
use crate::settings;
use anyhow::Result;

pub fn outer() -> Result<masque_rs::Pair> {
    masque_rs::pair(
        tls::context("CLIENT", false, "outer client", settings::GATEWAY_NAME)?,
        tls::context("GATEWAY", true, "outer gateway", settings::CLIENT_NAME)?,
        masque_rs::Config {
            server_name: settings::GATEWAY_NAME.into(),
            authority: settings::GATEWAY_NAME.into(),
            path: settings::CONNECT_IP_PATH.into(),
            client_ip: settings::CLIENT_IP,
            target_ips: settings::TARGET_IPS.to_vec(),
            mtu: settings::IP_MTU,
            timeout: settings::TIMEOUT,
            client_cid: settings::CLIENT_CID,
            server_cid: settings::SERVER_CID,
        },
    )
}

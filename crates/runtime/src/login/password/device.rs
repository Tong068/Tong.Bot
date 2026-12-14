use super::*;
use crate::core::login::password::DeviceChallenge;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

struct DeviceTokens {
    signature: Zeroizing<String>,
    uin_token: Zeroizing<String>,
}

struct Methods {
    scan: Option<DeviceTokens>,
    desktop: Option<Zeroizing<String>>,
    mobile: Option<Zeroizing<String>>,
}

pub(super) enum DeviceProof {
    Mobile(sms::Proof),
    Desktop(Zeroizing<Vec<u8>>),
}

const QR_URL_LIMIT: usize = 2953;

impl Methods {
    fn select(self, signer: &Context) -> Option<sms::Source> {
        if signer.supports_nt_sms()
            && let Some(signature) = self.desktop
        {
            return Some(sms::Source::Desktop(signature));
        }
        if signer.supports_login_sms()
            && let Some(link) = self.mobile
        {
            return Some(sms::Source::Mobile(link));
        }
        None
    }
}

fn methods(challenge: DeviceChallenge, uin: u32) -> Result<Methods> {
    let (urls, mut desktop, fallback_token, new_device) = match challenge {
        DeviceChallenge::NewDevice {
            urls,
            signature,
            uin_token,
        } => (urls, signature, uin_token, true),
        DeviceChallenge::AccountProtection(urls) => (urls, None, None, false),
    };
    let mut scan = None;
    let mut mobile = None;
    for link in urls {
        let url = qq_url(&link)?;
        if url.host_str() != Some("accounts.qq.com") || url.fragment().is_some() {
            continue;
        }
        let path = url.path().trim_end_matches('/');
        let mobile_page = matches!(
            path,
            "/safe/verify"
                | "/safe/phone/verify"
                | "/safe/up/sms/verify"
                | "/safe/uin/up/sms/verify"
        );
        let desktop_page = path == "/safe/nt/verify";
        if !mobile_page && !desktop_page {
            continue;
        }
        let mut signature = None;
        let mut uin_token = None;
        for (name, _) in url.query_pairs() {
            match name.as_ref() {
                "sig" => signature = Some(sms::signature_parameter(&url)?),
                "uin-token" | "uin_token" => {
                    check(uin_token.is_none(), "LOGIN_CHALLENGE_INVALID")?;
                    uin_token = Some(parameter(&url, &name)?);
                }
                "uin" => {
                    let account = parameter(&url, "uin")?;
                    check(
                        account.as_str() == "0" || *account == uin.to_string(),
                        "LOGIN_VERIFICATION_ACCOUNT_MISMATCH",
                    )?;
                }
                _ => {}
            }
        }
        if new_device && desktop.is_none() && (mobile_page || desktop_page) {
            desktop = signature.clone();
        }
        if new_device && scan.is_none() {
            let scan_signature = signature.clone().or_else(|| desktop.clone());
            let scan_token = uin_token.clone().or_else(|| fallback_token.clone());
            if let Some((signature, uin_token)) = scan_signature.zip(scan_token) {
                scan = Some(DeviceTokens {
                    signature,
                    uin_token,
                });
            }
        }
        if mobile_page && signature.is_some() && mobile.is_none() {
            mobile = Some(Zeroizing::new(link));
        }
    }
    if new_device
        && scan.is_none()
        && let Some((signature, uin_token)) = desktop.clone().zip(fallback_token)
    {
        scan = Some(DeviceTokens {
            signature,
            uin_token,
        });
    }
    check(
        scan.is_some() || desktop.is_some() || mobile.is_some(),
        if new_device {
            "LOGIN_SMS_UNAVAILABLE"
        } else {
            "LOGIN_ACCOUNT_PROTECTED"
        },
    )?;
    Ok(Methods {
        scan,
        desktop,
        mobile,
    })
}

async fn post(client: &reqwest::Client, url: &str, input: Value) -> Result<Value> {
    let error = Error {
        code: "LOGIN_DEVICE_FAILED",
    };
    let mut reply = client
        .post(url)
        .json(&input)
        .send()
        .await
        .map_err(|_| error.clone())?;
    check(reply.status().is_success(), error.code)?;
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = reply.chunk().await.map_err(|_| error.clone())? {
        check(bytes.len() + chunk.len() <= 65536, error.code)?;
        bytes.extend_from_slice(&chunk);
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| error.clone())?;
    check(
        result["ActionStatus"] == "OK" && result.get("ErrorCode").is_none_or(|code| code == 0),
        error.code,
    )?;
    Ok(result)
}

fn device_qr(link: &str, uin: u32) -> Result<(String, String)> {
    let error = Error {
        code: "LOGIN_CHALLENGE_INVALID",
    };
    let url = qq_url(link)?;
    check(
        url.host_str() == Some("accounts.qq.com")
            && matches!(url.path(), "/verify" | "/safe/scanresult")
            && url.fragment().is_none()
            && url.as_str().len() <= QR_URL_LIMIT,
        error.code,
    )?;
    for (name, _) in url.query_pairs() {
        if name == "uin" {
            let account = parameter(&url, "uin")?;
            check(
                account.as_str() == "0" || *account == uin.to_string(),
                "LOGIN_VERIFICATION_ACCOUNT_MISMATCH",
            )?;
        }
    }
    let value = parameter(&url, "str_url")?;
    let token = STANDARD.encode(value.replace('*', "+").replace('-', "/").replace("==", ""));
    Ok((url.to_string(), token))
}

fn device_success_token(reply: &Value) -> Option<Zeroizing<Vec<u8>>> {
    let value = reply.get("str_nt_succ_token")?.as_str()?;
    if value.is_empty() || value.len() > 32768 {
        return None;
    }
    Some(Zeroizing::new(value.as_bytes().to_vec()))
}

impl Attempt<'_> {
    pub(super) async fn verify_challenge(
        &mut self,
        challenge: DeviceChallenge,
    ) -> Result<Option<DeviceProof>> {
        let new_device = matches!(challenge, DeviceChallenge::NewDevice { .. });
        let options = match methods(challenge, self.uin) {
            Ok(options) => options,
            Err(error) => {
                self.signer
                    .login_completed(json!({"kind":"rejected"}))
                    .await?;
                return Err(error);
            }
        };
        let Methods {
            scan,
            desktop,
            mobile,
        } = options;
        let has_sms = desktop.is_some() || mobile.is_some();
        let source = Methods {
            scan: None,
            desktop,
            mobile,
        }
        .select(self.signer);
        if source.is_none() && scan.is_none() {
            self.signer
                .login_completed(json!({"kind":"rejected"}))
                .await?;
            return Err(Error {
                code: "LOGIN_SMS_SIGNER_UNAVAILABLE",
            });
        }
        let kind = if new_device {
            "new_device"
        } else {
            "account_protection"
        };
        self.signer
            .login_completed(json!({"kind":"challenge","challenge":{"kind":kind}}))
            .await?;
        let expires_at = core::clock_micros()? / 1000 + 180_000;
        let proof = match (scan, source) {
            (Some(tokens), Some(source)) => {
                match self
                    .ask_until(Prompt::DeviceChoice { sms: has_sms }, None, expires_at)
                    .await?
                {
                    Answer::Device => Some(self.verify_device(tokens, expires_at).await?),
                    Answer::ChooseSms => Some(self.verify_sms(source, expires_at).await?),
                    _ => {
                        return Err(Error {
                            code: "LOGIN_CHALLENGE_MISMATCH",
                        });
                    }
                }
            }
            (Some(tokens), None) => Some(self.verify_device(tokens, expires_at).await?),
            (None, Some(source)) => Some(self.verify_sms(source, expires_at).await?),
            (None, None) => unreachable!(),
        };
        if new_device {
            Ok(proof)
        } else {
            cancellable(self.cancel, self.signer.restart_password()).await?;
            Ok(None)
        }
    }

    async fn verify_device(
        &mut self,
        tokens: DeviceTokens,
        expires_at: u64,
    ) -> Result<DeviceProof> {
        let endpoint = format!(
            concat!(
                "https://oidb.tim.qq.com/v3/oidbinterface/",
                "oidb_0xc9e_8",
                "?uid={}&getqrcode=1&sdkappid=39998&actype=2"
            ),
            self.uin
        );
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error {
                code: "LOGIN_DEVICE_FAILED",
            })?;
        let request = json!({
            "uint32_flag":1,"uint32_url_type":0,
            "str_dev_auth_token":tokens.signature.as_str(),
            "str_uin_token":tokens.uin_token.as_str(),
            "str_dev_type":self.profile.os(),"str_dev_name":self.device.device_name,
        });
        let reply = cancellable(self.cancel, post(&client, &endpoint, request)).await?;
        let link = reply["str_url"]
            .as_str()
            .filter(|link| !link.is_empty())
            .ok_or(Error {
                code: "LOGIN_DEVICE_FAILED",
            })?;
        let (url, token) = device_qr(link, self.uin)?;
        let now = core::clock_micros()? / 1000;
        check(now < expires_at, "LOGIN_CHALLENGE_EXPIRED")?;
        let deadline = Instant::now() + Duration::from_millis(expires_at - now);
        let _waiting = self
            .verification
            .present(Prompt::Device { url }, expires_at);
        login_state(
            &self.ui.status,
            &self.ui.events,
            "waiting-for-device",
            "LOGIN_VERIFICATION_REQUIRED",
        )
        .await;
        let disconnected = self.conn.cancelled();
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(Error {code:"ABORTED"}),
                _ = disconnected.cancelled() => return Err(Error {code:"CONNECTION_CLOSED"}),
                _ = tokio::time::sleep_until(deadline) => return Err(Error {code:"LOGIN_CHALLENGE_EXPIRED"}),
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            self.maintain().await?;
            let reply = cancellable(
                self.cancel,
                post(
                    &client,
                    &endpoint,
                    json!({"uint32_flag":0,"bytes_token":token}),
                ),
            )
            .await?;
            check(Instant::now() < deadline, "LOGIN_CHALLENGE_EXPIRED")?;
            if let Some(signature) = device_success_token(&reply) {
                login_state(
                    &self.ui.status,
                    &self.ui.events,
                    "authenticating",
                    "LOGIN_VERIFICATION_SUBMITTED",
                )
                .await;
                return Ok(DeviceProof::Desktop(signature));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: u32 = 12345678;

    fn challenge(url: &str) -> DeviceChallenge {
        DeviceChallenge::NewDevice {
            urls: vec![url.to_owned()],
            signature: None,
            uin_token: None,
        }
    }

    #[test]
    fn new_device_challenge_offers_local_qr_and_preserves_sms_parameters() {
        for token in ["uin-token", "uin_token"] {
            let link = format!(
                "https://accounts.qq.com/safe/verify?sig=sample%2Bvalue&{token}=test%2Fuser&uin={ACCOUNT}"
            );
            let options = methods(challenge(&link), ACCOUNT).unwrap();
            let scan = options.scan.unwrap();
            assert_eq!(scan.signature.as_str(), "sample+value");
            assert_eq!(scan.uin_token.as_str(), "test/user");
            assert_eq!(options.mobile.unwrap().as_str(), link);
            let protected =
                methods(DeviceChallenge::AccountProtection(vec![link]), ACCOUNT).unwrap();
            assert!(protected.scan.is_none() && protected.mobile.is_some());
        }
    }

    #[test]
    fn challenge_device_fields_supply_scan_and_desktop_sms_inputs() {
        let options = methods(
            DeviceChallenge::NewDevice {
                urls: vec![],
                signature: Some(Zeroizing::new("device".into())),
                uin_token: Some(Zeroizing::new("user".into())),
            },
            ACCOUNT,
        )
        .unwrap();
        let scan = options.scan.unwrap();
        assert_eq!(scan.signature.as_str(), "device");
        assert_eq!(scan.uin_token.as_str(), "user");

        let options = methods(
            DeviceChallenge::NewDevice {
                urls: vec![],
                signature: Some(Zeroizing::new("device".into())),
                uin_token: None,
            },
            ACCOUNT,
        )
        .unwrap();
        assert!(options.scan.is_none() && options.desktop.is_some());
    }

    #[test]
    fn trusted_security_page_without_both_device_tokens_cannot_start_qr_confirmation() {
        let options = methods(
            challenge("https://accounts.qq.com/safe/verify?sig=page-signature"),
            ACCOUNT,
        )
        .unwrap();
        assert!(options.scan.is_none());
        assert!(options.desktop.is_some() && options.mobile.is_some());

        let options = methods(
            DeviceChallenge::NewDevice {
                urls: vec!["https://accounts.qq.com/safe/verify?sig=page-signature".into()],
                signature: Some(Zeroizing::new("device-signature".into())),
                uin_token: Some(Zeroizing::new("device-token".into())),
            },
            ACCOUNT,
        )
        .unwrap();
        let scan = options.scan.unwrap();
        assert_eq!(scan.signature.as_str(), "page-signature");
        assert_eq!(scan.uin_token.as_str(), "device-token");
    }

    #[test]
    fn device_success_token_preserves_non_ascii_and_control_bytes() {
        let reply: Value =
            serde_json::from_str(r#"{"str_nt_succ_token":"\u0001签名\u0000"}"#).unwrap();
        let expected = "\u{0001}签名\0";
        let token = device_success_token(&reply).unwrap();
        assert_eq!(token.as_slice(), expected.as_bytes());
    }

    #[test]
    fn device_success_token_rejects_missing_empty_wrong_type_and_oversized_values() {
        for reply in [
            json!({}),
            json!({"str_nt_succ_token":""}),
            json!({"str_nt_succ_token":false}),
            json!({"str_nt_succ_token":[1,2,3]}),
            json!({"str_nt_succ_token":"x".repeat(32769)}),
        ] {
            assert!(device_success_token(&reply).is_none());
        }

        let maximum = json!({"str_nt_succ_token":"x".repeat(32768)});
        assert_eq!(device_success_token(&maximum).unwrap().len(), 32768);
    }

    #[test]
    fn qr_url_requires_qq_confirmation_endpoint_and_single_parameter() {
        for path in ["/verify", "/safe/scanresult"] {
            let valid =
                format!("https://accounts.qq.com{path}?str_url=one%2Ftwo%2Bthree%3D%3D&from=qq");
            let (url, token) = device_qr(&valid, ACCOUNT).unwrap();
            assert_eq!(url, valid);
            assert!(!token.is_empty());
        }
        for link in [
            "https://evil.qq.com/verify?str_url=test",
            "https://accounts.qq.com/safe/verify?str_url=test",
            "https://accounts.qq.com/safe/scanresult/other?str_url=test",
            "https://accounts.qq.com/safe/scanresult?str_url=one&str_url=two",
            "https://accounts.qq.com/safe/scanresult?str_url=test&uin=87654321",
            "https://accounts.qq.com/safe/scanresult?str_url=test#fragment",
            "https://evil.qq.com/safe/scanresult?str_url=test",
            "https://accounts.qq.com/verify?str_url=one&str_url=two",
            "https://accounts.qq.com/verify?str_url=test&uin=87654321",
            "https://accounts.qq.com/verify?str_url=test#fragment",
        ] {
            assert!(device_qr(link, ACCOUNT).is_err());
        }
    }

    #[test]
    fn untrusted_mismatched_or_ambiguous_links_cannot_start_device_or_sms_verification() {
        for link in [
            "http://accounts.qq.com/safe/verify?sig=test&uin-token=user",
            "https://accounts.qq.com.other.invalid/safe/verify?sig=test&uin-token=user",
            "https://other.qq.com/safe/verify?sig=test&uin-token=user",
            "https://user@accounts.qq.com/safe/verify?sig=test&uin-token=user",
            "https://accounts.qq.com/redirect?sig=test&uin-token=user",
            "https://accounts.qq.com/safe/verify?sig=one&sig=two&uin-token=user",
            "https://accounts.qq.com/safe/verify?sig=test&uin-token=one&uin_token=two",
            "https://accounts.qq.com/safe/verify?sig=test&uin=87654321&uin-token=user",
            "https://accounts.qq.com/safe/verify?sig=%0A&uin-token=user",
            "https://accounts.qq.com/safe/verify",
        ] {
            assert!(methods(challenge(link), ACCOUNT).is_err());
        }
    }
}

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
    phone: Option<String>,
    desktop_sig: Option<Zeroizing<String>>,
}

pub(super) enum DeviceProof {
    Mobile(sms::Proof),
    Succeed(Zeroizing<Vec<u8>>),
}

const QR_URL_LIMIT: usize = 2953;

fn methods(challenge: DeviceChallenge, uin: u32) -> Result<Methods> {
    let (urls, fallback_signature, fallback_token, allow_scan) = match challenge {
        DeviceChallenge::NewDevice {
            urls,
            signature,
            uin_token,
        } => (urls, signature, uin_token, true),
        DeviceChallenge::AccountProtection(urls) => (urls, None, None, false),
    };
    let mut scan = None;
    let mut phone = None;
    let mut desktop_sig = fallback_signature.clone();
    for link in urls {
        let url = qq_url(&link)?;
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
        let path = url.path().trim_end_matches('/');
        let security_page = url.host_str() == Some("accounts.qq.com")
            && matches!(
                path,
                "/safe/verify"
                    | "/safe/phone/verify"
                    | "/safe/up/sms/verify"
                    | "/safe/uin/up/sms/verify"
            )
            && url.as_str().len() <= QR_URL_LIMIT
            && signature.is_some();
        if allow_scan
            && desktop_sig.is_none()
            && (security_page
                || (url.host_str() == Some("accounts.qq.com") && path == "/safe/nt/verify"))
        {
            desktop_sig = signature.clone();
        }
        if allow_scan && scan.is_none() && (signature.is_some() || uin_token.is_some()) {
            scan = signature
                .or_else(|| fallback_signature.clone())
                .zip(uin_token.or_else(|| fallback_token.clone()));
        }
        if security_page {
            phone = Some(url.into());
            break;
        }
    }
    let scan =
        scan.or_else(|| fallback_signature.zip(fallback_token))
            .map(|(signature, uin_token)| DeviceTokens {
                signature,
                uin_token,
            });
    check(
        scan.is_some() || phone.is_some(),
        if allow_scan {
            "LOGIN_CHALLENGE_UNSUPPORTED"
        } else {
            "LOGIN_ACCOUNT_PROTECTED"
        },
    )?;
    Ok(Methods {
        scan,
        phone,
        desktop_sig,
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

impl Attempt<'_> {
    pub(super) async fn verify_challenge(
        &mut self,
        challenge: DeviceChallenge,
    ) -> Result<Option<DeviceProof>> {
        let new_device = matches!(challenge, DeviceChallenge::NewDevice { .. });
        let active = new_device || self.signer.supports_login_sms();
        if active {
            let kind = if new_device {
                "new_device"
            } else {
                "account_protection"
            };
            self.signer
                .login_completed(json!({"kind":"challenge","challenge":{"kind":kind}}))
                .await?;
        }
        let result = self.choose_verification(challenge).await;
        if !active {
            self.signer
                .login_completed(json!({"kind":"rejected"}))
                .await?;
        }
        let proof = result?;
        if proof.is_none() {
            cancellable(self.cancel, self.signer.restart_password(active)).await?;
        }
        Ok(proof)
    }

    async fn choose_verification(
        &mut self,
        challenge: DeviceChallenge,
    ) -> Result<Option<DeviceProof>> {
        let new_device = matches!(challenge, DeviceChallenge::NewDevice { .. });
        let Methods {
            scan,
            phone,
            desktop_sig,
        } = methods(challenge, self.uin)?;
        let source = desktop_sig
            .as_deref()
            .filter(|_| self.signer.supports_nt_sms())
            .map(|sig| sms::Source::Desktop(sig))
            .or_else(|| {
                phone
                    .as_deref()
                    .filter(|_| self.signer.supports_login_sms())
                    .map(sms::Source::Mobile)
            });
        let mut expires_at = core::clock_micros()? / 1000 + 180_000;
        if phone.is_some() || source.is_some() {
            let sms = source.is_some();
            let use_phone = scan.is_none()
                || matches!(
                    self.ask_until(Prompt::DeviceChoice { sms }, None, expires_at)
                        .await?,
                    Answer::Phone
                );
            if use_phone {
                let sms_error = if let Some(source) = source {
                    match self.verify_sms(source, &mut expires_at).await? {
                        sms::Outcome::Passed(proof) => {
                            return Ok(new_device.then_some(proof));
                        }
                        sms::Outcome::Phone(reason) => reason,
                    }
                } else {
                    let code = if self.signer.is_mac() {
                        "LOGIN_SMS_PROFILE_UNAVAILABLE"
                    } else {
                        "LOGIN_SMS_SIGNER_UNAVAILABLE"
                    };
                    self.ui.events.publish(
                        "login-phone-fallback",
                        json!({"stage":"choose_verification","code":code}),
                    );
                    None
                };
                if let Some(url) = phone.as_ref() {
                    let prompt = Prompt::Phone {
                        url: url.clone(),
                        device: scan.is_some(),
                        sms_error,
                    };
                    match self.ask_until(prompt, None, expires_at).await? {
                        Answer::Continue => return Ok(None),
                        Answer::Device => {}
                        _ => {
                            return Err(Error {
                                code: "LOGIN_CHALLENGE_MISMATCH",
                            });
                        }
                    }
                }
            }
        }
        let tokens = scan.ok_or(Error {
            code: "LOGIN_CHALLENGE_UNSUPPORTED",
        })?;
        match (self.verify_device(tokens, expires_at).await, phone) {
            (Ok(proof), _) => Ok(Some(DeviceProof::Succeed(proof))),
            (
                Err(Error {
                    code: "LOGIN_DEVICE_FAILED",
                }),
                Some(url),
            ) => {
                let answer = self
                    .ask_until(
                        Prompt::Phone {
                            url,
                            device: false,
                            sms_error: None,
                        },
                        None,
                        expires_at,
                    )
                    .await?;
                check(
                    matches!(answer, Answer::Continue),
                    "LOGIN_CHALLENGE_MISMATCH",
                )?;
                Ok(None)
            }
            (Err(error), _) => Err(error),
        }
    }

    async fn verify_device(
        &mut self,
        tokens: DeviceTokens,
        expires_at: u64,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let endpoint = format!(
            "https://oidb.tim.qq.com/v3/oidbinterface/oidb_0xc9e_8?uid={}&getqrcode=1&sdkappid=39998&actype=2",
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
        let url = qq_url(link)?;
        check(
            url.as_str().len() <= QR_URL_LIMIT,
            "LOGIN_CHALLENGE_INVALID",
        )?;
        let value = parameter(&url, "str_url")?;
        let token = STANDARD.encode(value.replace('*', "+").replace('-', "/").replace("==", ""));
        let now = core::clock_micros()? / 1000;
        check(now < expires_at, "LOGIN_CHALLENGE_EXPIRED")?;
        let deadline = Instant::now() + Duration::from_millis(expires_at - now);
        let _waiting = self.verification.present(
            Prompt::Device {
                url: url.to_string(),
            },
            expires_at,
        );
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
            if let Some(sig) = reply["str_nt_succ_token"]
                .as_str()
                .filter(|value| !value.is_empty())
            {
                login_state(
                    &self.ui.status,
                    &self.ui.events,
                    "authenticating",
                    "LOGIN_VERIFICATION_SUBMITTED",
                )
                .await;
                return Ok(Zeroizing::new(sig.as_bytes().to_vec()));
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
    fn phone_page_keeps_qq_query_and_recognizes_both_token_spellings() {
        for token in ["uin-token", "uin_token"] {
            let link = format!(
                "https://accounts.qq.com/safe/verify?sig=sample%2Bvalue&{token}=test%2Fuser&uin={ACCOUNT}"
            );
            let options = methods(challenge(&link), ACCOUNT).unwrap();
            assert_eq!(options.phone.as_deref(), Some(link.as_str()));
            let scan = options.scan.unwrap();
            assert_eq!(scan.signature.as_str(), "sample+value");
            assert_eq!(scan.uin_token.as_str(), "test/user");
            let protected =
                methods(DeviceChallenge::AccountProtection(vec![link]), ACCOUNT).unwrap();
            assert!(protected.phone.is_some() && protected.scan.is_none());
        }
    }

    #[test]
    fn device_fields_provide_scan_parameters_without_inventing_a_phone_url() {
        let options = methods(
            DeviceChallenge::NewDevice {
                urls: vec![],
                signature: Some(Zeroizing::new("device".into())),
                uin_token: Some(Zeroizing::new("user".into())),
            },
            ACCOUNT,
        )
        .unwrap();
        assert!(options.scan.is_some() && options.phone.is_none());
        let link = "https://accounts.qq.com/safe/phone/verify?sig=sample";
        let options = methods(
            DeviceChallenge::NewDevice {
                urls: vec![link.into()],
                signature: None,
                uin_token: Some(Zeroizing::new("user".into())),
            },
            ACCOUNT,
        )
        .unwrap();
        assert_eq!(options.phone.as_deref(), Some(link));
        assert_eq!(options.scan.unwrap().uin_token.as_str(), "user");
    }

    #[test]
    fn untrusted_mismatched_or_ambiguous_links_cannot_start_phone_verification() {
        for link in [
            "http://accounts.qq.com/safe/verify?sig=test",
            "https://accounts.qq.com.other.invalid/safe/verify?sig=test",
            "https://other.qq.com/safe/verify?sig=test",
            "https://user@accounts.qq.com/safe/verify?sig=test",
            "https://accounts.qq.com/redirect?sig=test",
            "https://accounts.qq.com/safe/verify?sig=one&sig=two",
            "https://accounts.qq.com/safe/verify?sig=test&uin-token=one&uin_token=two",
            "https://accounts.qq.com/safe/verify?sig=test&uin=87654321",
            "https://accounts.qq.com/safe/verify?sig=%0A",
            "https://accounts.qq.com/safe/verify",
            &format!(
                "https://accounts.qq.com/safe/verify?sig={}",
                "a".repeat(QR_URL_LIMIT)
            ),
        ] {
            assert!(methods(challenge(link), ACCOUNT).is_err());
        }
    }
}

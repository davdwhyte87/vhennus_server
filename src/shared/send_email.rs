use awc::Client;
use base64::engine::general_purpose;
use base64::Engine;
use handlebars::Handlebars;
use lettre::transport::smtp::authentication::Credentials;
use std::error::Error;
use std::fs;

use lettre::message::header::ContentType;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use log::{debug, error};
use serde_derive::{Deserialize, Serialize};

use crate::shared::config::CONFIG;
use crate::shared::error::AppError;

pub struct EmailData {
    pub subject: String,
    pub to: String,
    pub body: String,
}

pub struct EmailService {
    api_url: String,
    client: reqwest::Client,
}
#[derive(Debug, Deserialize)]
struct AccessTokenResponse {
    access_token: String,
    token_type: String,
    expires_in: i64,
}

#[derive(Debug, Serialize)]
struct SendEmailRequest {
    email: EmailDetails,
}

#[derive(Debug, Serialize)]
struct EmailDetails {
    subject: String,
    from: SenderInfo,
    to: Vec<RecipientInfo>,
    html: String,
    text: String,
    auto_plain_text: bool,
}
#[derive(Debug, Serialize)]
struct RecipientInfo {
    email: String,
}

#[derive(Debug, Serialize)]
struct SenderInfo {
    name: String,
    email: String,
}

impl EmailService {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
            api_url: "https://api.sendpulse.com".to_string(),
        }
    }

    async fn get_access_token(&self) -> Result<String, reqwest::Error> {
        let response = self
            .client
            .post(&format!("{}/oauth/access_token", self.api_url))
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", &*CONFIG.send_plus_client_id),
                ("client_secret", &*CONFIG.send_plus_client_secrete),
            ])
            .send()
            .await?
            .json::<AccessTokenResponse>()
            .await?;

        Ok(format!("Bearer {}", response.access_token))
    }
    pub async fn send_email(
        &self,
        to_email: &str,
        subject: &str,
        html_body: &str,
    ) -> Result<(), reqwest::Error> {
        let auth_token = self.get_access_token().await?;
        let from_email = "team@vhennus.org";
        let from_name = "Vhennus";

        let email_request = SendEmailRequest {
            email: EmailDetails {
                subject: subject.to_string(),
                from: SenderInfo {
                    name: from_name.to_string(),
                    email: from_email.to_string(),
                },
                to: vec![RecipientInfo {
                    email: to_email.to_string(),
                }],
                html: general_purpose::STANDARD.encode(html_body),
                text: html_body.to_string(),
                auto_plain_text: true,
            },
        };
        //debug!("mail html: {}", html_body);
        self.client
            .post(&format!("{}/smtp/emails", self.api_url))
            .header("Authorization", auth_token)
            .json(&email_request)
            .send()
            .await?;

        Ok(())
    }

    pub async fn send_test_email(&self) -> Result<(), AppError> {
        match Self::send_email(
            self,
            "kingstonwhyte87@gmail.com",
            "Donnu",
            "<h1>kingstonwhyte8787</h1>",
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(e) => {
                error!("{}", e);
                return Err(AppError::SendMailError);
            }
        }
    }

    pub async fn send_signup_email2(
        &self,
        reciever_email: String,
        code: String,
    ) -> Result<(), AppError> {
        let template_path = "templates/signup_email_template.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {
            code: String,
        }
        let context = EmailContext { code: code.clone() };

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        match Self::send_email(&self, &reciever_email, "Vhennus Signup", &rendered_body).await {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{}", err);
                Err(AppError::SendMailError)
            }
        }
    }

    pub async fn send_reset_password_email2(
        &self,
        reciever_email: String,
        code: String,
    ) -> Result<(), AppError> {
        let template_path = "templates/reset_password_email.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {
            code: String,
        }
        let context = EmailContext { code: code.clone() };

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        match Self::send_email(
            &self,
            &reciever_email,
            "Vhennus Reset Password",
            &rendered_body,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{}", err);
                Err(AppError::SendMailError)
            }
        }
    }

    pub async fn send_signup_email(
        reciever_email: String,
        code: String,
    ) -> Result<(), Box<dyn Error>> {
        let mailer: AsyncSmtpTransport<Tokio1Executor> =
            AsyncSmtpTransport::<Tokio1Executor>::relay("smtp.zoho.com")
                .unwrap()
                .credentials(Credentials::new(
                    CONFIG.email.clone(),
                    CONFIG.email_password.clone(),
                ))
                .build();
        let template_path = "templates/signup_email_template.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {
            code: String,
        }
        let context = EmailContext { code: code.clone() };

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        let email = Message::builder()
            .from("hello@vhennus.com".parse().unwrap())
            .to(reciever_email.parse().unwrap())
            .subject("Signup Email")
            .header(ContentType::TEXT_HTML)
            .body(rendered_body)
            .unwrap();

        match mailer.send(email).await {
            Ok(_) => Ok(()),
            Err(e) => {
                log::error!("Failed to send email: {}", e);
                Err(Box::new(e))
            }
        }
    }

    pub async fn send_reset_password_email(
        reciever_email: String,
        code: String,
    ) -> Result<(), Box<dyn Error>> {
        let mailer: AsyncSmtpTransport<Tokio1Executor> =
            AsyncSmtpTransport::<Tokio1Executor>::relay("smtp.zoho.com")
                .unwrap()
                .credentials(Credentials::new(
                    CONFIG.email.clone(),
                    CONFIG.email_password.clone(),
                ))
                .build();
        let template_path = "templates/reset_password_email.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {
            code: String,
        }
        let context = EmailContext { code: code.clone() };

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        let email = Message::builder()
            .from("hello@vhennus.com".parse().unwrap())
            .to(reciever_email.parse()?)
            .subject("Reset Password Email")
            .header(ContentType::TEXT_HTML)
            .body(rendered_body)
            .unwrap();

        match mailer.send(email).await {
            Ok(_) => Ok(()),
            Err(e) => {
                log::error!("Failed to send email: {}", e);
                Err(Box::new(e))
            }
        }
    }

    pub async fn send_membership_approved_email(
        &self,
        reciever_email: String,
        user_name: String,
    ) -> Result<(), AppError> {
        let template_path = "templates/membership_approved_email.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {
            user_name: String,
        }
        let context = EmailContext {
            user_name: user_name.clone(),
        };

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        match Self::send_email(
            &self,
            &reciever_email,
            "Welcome to the Civilization — Vhennus Membership Approved",
            &rendered_body,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{}", err);
                Err(AppError::SendMailError)
            }
        }
    }

    pub async fn send_ref_reminder_email(&self, reciever_email: String) -> Result<(), AppError> {
        let template_path = "templates/ref_reminder.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {}
        let context = EmailContext {};

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        match Self::send_email(&self, &reciever_email, "Referral Reminder", &rendered_body).await {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{}", err);
                Err(AppError::SendMailError)
            }
        }
    }

    pub async fn send_event_reminder_email(&self, reciever_email: String) -> Result<(), AppError> {
        let template_path = "templates/event.hbs";
        let template_content =
            fs::read_to_string(template_path).expect("Failed to read email template file");
        #[derive(Serialize)]
        struct EmailContext {}
        let context = EmailContext {};

        let mut handlebars = Handlebars::new();
        handlebars
            .register_template_string("email_template", &template_content)
            .expect("Failed to register template");
        let rendered_body = handlebars
            .render("email_template", &context)
            .expect("Failed to render template");

        match Self::send_email(&self, &reciever_email, "Weekly AMA Session", &rendered_body).await {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{}", err);
                Err(AppError::SendMailError)
            }
        }
    }
}

// use handlebars::Handlebars;
// use lettre::transport::smtp::authentication::Credentials;
// use lettre::{Message, SmtpTransport, Transport};
// use lettre::message::header;
// use serde_json::json;
// use crate::models::helper::EmailData;
//
//
// pub const ACTIVATE_EMAIL:&str ="\
// <h1>Activation</h1>
// <p>This is your activation code {}
// ";
// pub fn send_email(email_data:EmailData)->bool{
//     let email = Message::builder()
//         .from("HDOS <team@hdos.org>".parse().unwrap())
//         .reply_to("HDOS <team@hdos.org>".parse().unwrap())
//         .header(header::ContentType::TEXT_HTML)
//         .to(email_data.to.parse().unwrap())
//         .subject(email_data.subject)
//         .body(email_data.body)
//         .unwrap();
//
//     let creds = Credentials::new("vhenngames@gmail.com".to_string(), "grmkcavvcvjxpfzu".to_string());
//
// // Open a remote connection to gmail
//     let mailer = SmtpTransport::relay("smtp.gmail.com")
//         .unwrap()
//         .credentials(creds)
//         .build();
//
// // Send the email
//     match mailer.send(&email) {
//         Ok(_) =>{
//             println!("Email sent successfully!");
//             return true;
//         } ,
//         Err(e) => {
//             println!("Could not send email: {:?}", e);
//             return false;
//         },
//     }
//
// }
//
// pub fn get_body(json_values:serde_json::Value)->String{
//     let mut reg = Handlebars::new();
//     reg.register_template_file ("email", "html/activate_new_account.hbs").unwrap();
//     let order_email_content = reg.render ("email", &serde_json::json!(json_values)).unwrap();
//     return order_email_content
// }

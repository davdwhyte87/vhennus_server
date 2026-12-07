use actix_web::error::ErrorUnauthorized;
use actix_web::{
    cookie::time::error,
    dev::Path,
    get, post,
    web::{self, Data, ReqData},
    Error, HttpRequest, HttpResponse,
};
use actix_ws::handle;
use mongodb::bson::doc;
use serde::Deserialize;
use sqlx::PgPool;

use crate::chat::models::{
    Chat, ChatPair, ChatPairView, ChatView, Circle, CreateChatReq, CreateGroupChatReq,
    GetChatsView, MarkReadReq, UnreadResp,
};
use crate::chat::service::{chat_ws_service, ChatPairService, ChatService, ChatSessions};
use crate::shared::auth::{decode_token, Claims};
use crate::shared::general::get_current_time_stamp;
use crate::shared::response::GenericResp;

#[post("/create")]
pub async fn create_chat(
    pool: Data<PgPool>,
    req: Result<web::Json<CreateChatReq>, actix_web::Error>,
    claim: Option<ReqData<Claims>>,
) -> HttpResponse {
    let mut respData = GenericResp::<ChatView> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };
    let req = match req {
        Ok(data) => data,
        Err(err) => {
            log::error!("validation  error  {}", err.to_string());
            respData.message = "Validation error".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };

    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();

            return HttpResponse::Unauthorized().json(respData);
        }
    };

    let mut chat = Chat {
        id: "".to_string(),
        pair_id: if req.pair_id.is_some() {
            req.pair_id.clone().unwrap()
        } else {
            "".to_string()
        },
        sender: claim.user_name.clone(),
        receiver: req.receiver.clone(),
        message: "".to_string(),
        image: None,
        reply_to_id: req.reply_to_id.clone(),
        created_at: get_current_time_stamp().parse().unwrap(),
        updated_at: get_current_time_stamp().parse().unwrap(),
    };
    if req.message.is_some() {
        chat.message = req.message.clone().unwrap_or_default()
    }
    if req.image.is_some() {
        chat.image = Some(req.image.clone().unwrap_or_default())
    }

    match ChatService::create_chat(&pool, chat).await {
        Ok(created) => {
            respData.data = Some(created);
            respData.message = "ok".to_string();
            respData.server_message = None;
            return HttpResponse::Ok().json(respData);
        }
        Err(err) => {
            log::error!("error creating chat: {}", err);
            respData.message = "Error sending message".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::BadRequest().json(respData);
        }
    };
}

#[derive(Deserialize)]
struct ChatPath {
    id: String,
}

#[derive(Deserialize)]
struct ChatPathName {
    name: String,
}

#[get("/get_pair/{id}")]
pub async fn get_by_pair(
    pool: Data<PgPool>,
    path: web::Path<ChatPath>,
    claim: Option<ReqData<Claims>>,
) -> HttpResponse {
    let mut respData = GenericResp::<Vec<ChatView>> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };

    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();
            return HttpResponse::Unauthorized().json(respData);
        }
    };

    // only members of the pair may read its chats
    let pair = match ChatPairService::find_pair_by_id(&pool, path.id.clone()).await {
        Ok(data) => data,
        Err(_) => {
            respData.message = "Chat not found".to_string();
            respData.server_message = None;
            respData.data = None;
            return HttpResponse::NotFound().json(respData);
        }
    };
    if pair.user1 != claim.user_name && pair.user2 != claim.user_name {
        respData.message = "You are not a member of this chat".to_string();
        respData.server_message = None;
        respData.data = None;
        return HttpResponse::Forbidden().json(respData);
    }

    let chats = match ChatService::get_chats_by_pair_id(&pool, path.id.clone()).await {
        Ok(data) => data,
        Err(err) => {
            log::error!("error getting chats {}", err);
            respData.message = "error getting chats".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };
    let chats = ChatService::to_views(&pool, &path.id, chats).await;

    respData.message = "ok".to_string();
    respData.server_message = None;
    respData.data = Some(chats);
    return HttpResponse::Ok().json(respData);
}

#[get("/unread")]
pub async fn get_unread(pool: Data<PgPool>, claim: Option<ReqData<Claims>>) -> HttpResponse {
    let mut respData = GenericResp::<UnreadResp> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };
    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();
            return HttpResponse::Unauthorized().json(respData);
        }
    };
    match ChatPairService::get_unread(&pool, claim.user_name.clone()).await {
        Ok(data) => {
            respData.message = "ok".to_string();
            respData.server_message = None;
            respData.data = Some(data);
            return HttpResponse::Ok().json(respData);
        }
        Err(err) => {
            log::error!("error getting unread chats {}", err);
            respData.message = "Error getting unread chats".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };
}

#[post("/mark_read")]
pub async fn mark_read(
    pool: Data<PgPool>,
    req: web::Json<MarkReadReq>,
    claim: Option<ReqData<Claims>>,
) -> HttpResponse {
    let mut respData = GenericResp::<String> {
        message: "".to_string(),
        server_message: None,
        data: None,
    };
    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();
            return HttpResponse::Unauthorized().json(respData);
        }
    };
    match ChatPairService::mark_read(&pool, claim.user_name.clone(), req.pair_id.clone()).await {
        Ok(_) => {
            respData.message = "ok".to_string();
            return HttpResponse::Ok().json(respData);
        }
        Err(err) => {
            log::error!("error marking chat read {}", err);
            respData.message = "Error marking chat as read".to_string();
            respData.server_message = Some(err.to_string());
            return HttpResponse::BadRequest().json(respData);
        }
    };
}

#[derive(Deserialize)]
struct GetChatspath {
    user_name: String,
}

#[get("/get_chats/{user_name}")]
pub async fn get_chats(
    pool: Data<PgPool>,
    path: web::Path<GetChatspath>,
    claim: Option<ReqData<Claims>>,
) -> HttpResponse {
    let mut respData = GenericResp::<GetChatsView> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };

    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();
            respData.server_message = None;
            respData.data = None;
            return HttpResponse::Unauthorized().json(respData);
        }
    };

    let chat_pair = match ChatPairService::find_chat_pair(
        &pool,
        path.user_name.clone(),
        claim.user_name.clone(),
    )
    .await
    {
        Ok(data) => data,
        Err(err) => {
            log::error!("error getting chat pair {}", err);
            respData.message = "error getting chat pair".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };
    let chat_pair_resp = chat_pair.clone();
    let pair_id = chat_pair.clone().id;

    let chats = match ChatService::get_chats_by_pair_id(&pool, pair_id).await {
        Ok(data) => data,
        Err(err) => {
            log::error!("error getting chats {}", err);
            respData.message = "error getting chats".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };
    let chats = ChatService::to_views(&pool, &chat_pair_resp.id, chats).await;

    let get_chats_view = GetChatsView {
        chats: chats,
        chat_pair: chat_pair_resp,
    };
    respData.message = "ok".to_string();
    respData.server_message = None;
    respData.data = Some(get_chats_view);
    return HttpResponse::Ok().json(respData);
}

// #[get("/get_all_chats")]
// pub async fn get_all_chats(
//     claim:Option<ReqData<Claims>>,
//     database:Data<MongoService>,
// )->HttpResponse{
//     let mut respData = GenericResp::<Vec<Chat>>{
//         message:"".to_string(),
//         server_message: Some("".to_string()),
//         data: None
//     };
//     let claim = match claim {
//         Some(claim)=>{claim},
//         None=>{
//             respData.message = "Unauthorized".to_string();
//
//             return HttpResponse::Unauthorized()
//                 .json(
//                     respData
//                 )
//         }
//     };
//
//     let chats = match ChatService::get_user_chats(&database.db, claim.user_name.clone()).await{
//         Ok(data)=>{data},
//         Err(err)=>{
//             log::error!("error getting chats {}", err.to_string());
//             respData.message = "error getting chats".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json( respData);
//         }
//     };
//     respData.message = "ok".to_string();
//     respData.server_message = None;
//     respData.data = Some(chats);
//     return HttpResponse::Ok().json(respData)
// }

#[derive(Deserialize)]
pub struct UserNamePath {
    pub user_name: String,
}
// #[get("/create_chat_pair/{user_name}")]
// pub async fn create_chat_pair(
//     database:Data<MongoService>,
//     path: web::Path<UserNamePath>,
//     claim:Option<ReqData<Claims>>
// )->HttpResponse{
//
//     let mut respData = GenericResp::<ChatPair>{
//         message:"".to_string(),
//         server_message: Some("".to_string()),
//         data: None
//     };
//
//
//     let claim = match claim {
//         Some(claim)=>{claim},
//         None=>{
//             respData.message = "Unauthorized".to_string();
//
//             return HttpResponse::Unauthorized()
//                 .json(
//                     respData
//                 )
//         }
//     };
//
//     //check if the username is correct
//     match UserService::get_by_(&database.db, doc! {"user_name":path.user_name.clone()}).await{
//         Ok(data)=>{
//             match data{
//                 Some(_)=>{},
//                 None=>{
//                     respData.message = "User is not found".to_string();
//                     respData.server_message = None;
//                     respData.data = None;
//                     return HttpResponse::BadRequest().json( respData);
//                 }
//             }
//         },
//         Err(err)=>{
//             log::error!("error getting suer   {}", err.to_string());
//             respData.message = "Error getting user".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json( respData);
//         }
//     }
//
//     let chat_pair = ChatPair{
//         id : uuid::Uuid::new_v4().to_string(),
//         user_name: claim.user_name.clone(),
//         users_ids: vec![claim.user_name.clone(), path.user_name.clone()],
//         users: None,
//         last_message : "".to_string(),
//         all_read: true,
//         created_at: get_current_time_stamp(),
//         updated_at: get_current_time_stamp()
//     };
//
//     let res = match ChatPairService::create_chat_pair(&database.db, &chat_pair).await {
//         Ok(data)=>{data},
//         Err(err)=>{
//             log::error!("error creating chat  {}", err.to_string());
//             respData.message = "Error creating chat pair".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json( respData);
//         }
//     };
//
//     respData.message = "ok".to_string();
//     respData.server_message = None;
//     respData.data = Some(res);
//     return HttpResponse::Ok().json(respData)
// }

#[derive(Deserialize)]
struct FindChatPairPath {
    pub user_name: String,
}

#[get("/find_chat_pair/{user_name}")]
pub async fn find_chat_pair(
    pool: Data<PgPool>,
    claim: Option<ReqData<Claims>>,
    path: web::Path<FindChatPairPath>,
) -> HttpResponse {
    let mut respData = GenericResp::<ChatPairView> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };

    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();

            return HttpResponse::Unauthorized().json(respData);
        }
    };

    let res = match ChatPairService::find_chat_pair(
        &pool,
        claim.user_name.clone(),
        path.user_name.clone(),
    )
    .await
    {
        Ok(data) => data,
        Err(err) => {
            log::error!("error getting chats  {}", err.to_string());
            respData.message = "Error getting chat pairs".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };

    respData.message = "ok".to_string();
    respData.server_message = None;
    respData.data = Some(res);
    return HttpResponse::Ok().json(respData);
}

#[get("/get_my_chat_pairs")]
pub async fn get_my_chat_pairs(pool: Data<PgPool>, claim: Option<ReqData<Claims>>) -> HttpResponse {
    let mut respData = GenericResp::<Vec<ChatPairView>> {
        message: "".to_string(),
        server_message: Some("".to_string()),
        data: None,
    };

    let claim = match claim {
        Some(claim) => claim,
        None => {
            respData.message = "Unauthorized".to_string();

            return HttpResponse::Unauthorized().json(respData);
        }
    };

    let res = match ChatPairService::get_all_my_chat_pairs(&pool, claim.user_name.clone()).await {
        Ok(data) => data,
        Err(err) => {
            log::error!("error getting chats  {}", err.to_string());
            respData.message = "Error getting chat pairs".to_string();
            respData.server_message = Some(err.to_string());
            respData.data = None;
            return HttpResponse::InternalServerError().json(respData);
        }
    };

    respData.message = "ok".to_string();
    respData.server_message = None;
    respData.data = Some(res);
    return HttpResponse::Ok().json(respData);
}

// #[post("/create")]
// pub async fn create_group_chat(
//     database:Data<MongoService>,
//     req: Result<web::Json<CreateGroupChatReq>, actix_web::Error>,
//     claim:Option<ReqData<Claims>>
// )->HttpResponse{
//
//     let mut respData = GenericResp::<Chat>{
//         message:"".to_string(),
//         server_message: Some("".to_string()),
//         data: None
//     };
//     let req = match req {
//         Ok(data)=>{data},
//         Err(err)=>{
//             log::error!("validation  error  {}", err.to_string());
//             respData.message = "Validation error".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json( respData);
//         }
//     };
//
//     let claim = match claim {
//         Some(claim)=>{claim},
//         None=>{
//             respData.message = "Unauthorized".to_string();
//
//             return HttpResponse::Unauthorized()
//                 .json(
//                     respData
//                 )
//         }
//     };
//
//     // check if members are empty
//     if req.members.is_empty() {
//         respData.message = "Validation error, Circle must have a member".to_string();
//         respData.server_message = Some("Circle must have a member".to_string());
//         respData.data = None;
//         return HttpResponse::BadRequest().json(respData)
//     }
//
//
//     let mut circle = Circle{
//         id: uuid::Uuid::new_v4().to_string(),
//         name: req.name.clone(),
//         display_name: req.display_name.clone(),
//         owner: claim.user_name.clone(),
//         members: req.members.clone(),
//         is_private: false,
//         image: req.image.clone(),
//         created_at: get_current_time_stamp(),
//         updated_at:get_current_time_stamp()
//     };
//
//
//
//     match CircleService::create_circle(&database.db, &circle).await{
//         Ok(_)=>{},
//         Err(err)=>{
//             log::error!("{}", err)
//         }
//     };
//
//     return HttpResponse::Ok().json({})
// }

//get group chats
// #[get("/get_chats/{name}")]
// pub async fn get_group_chats(
//     database:Data<MongoService>,
//     path: web::Path<ChatPathName>,
//     claim:Option<ReqData<Claims>>
// )->HttpResponse{
//
//     let mut respData = GenericResp::<Vec<Chat>>{
//         message:"".to_string(),
//         server_message: Some("".to_string()),
//         data: None
//     };
//
//     let chats = match ChatService::get_chats_by_pair_id(&database.db, path.name.clone()).await{
//         Ok(data)=>{
//             data
//         },
//         Err(err)=>{
//             log::error!("{}", err);
//             respData.message = "Error getting chats data".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json(respData);
//         }
//     };
//
//     respData.message = "Ok".to_string();
//     respData.server_message = None;
//     respData.data = Some(chats);
//     return HttpResponse::Ok().json(respData)
//
// }

//get circle
// #[get("/get_circle/{name}")]
// pub async fn get_circle(
//     database:Data<MongoService>,
//     path: web::Path<ChatPathName>,
//     claim:Option<ReqData<Claims>>
// )->HttpResponse{
//     let mut respData = GenericResp::<Circle>{
//         message:"".to_string(),
//         server_message: Some("".to_string()),
//         data: None
//     };
//
//     let circle = match CircleService::get_circle(&database.db, path.name.clone()).await{
//         Ok(data)=>{
//             match data{
//                 Some(data)=>{data},
//                 None=>{
//                     respData.message = "No circle found".to_string();
//                     respData.server_message = None;
//                     respData.data = None;
//                     return HttpResponse::BadRequest().json(respData);
//                 }
//             }
//         },
//         Err(err)=>{
//             log::error!("{}", err);
//             respData.message = "Error getting circle data".to_string();
//             respData.server_message = Some(err.to_string());
//             respData.data = None;
//             return HttpResponse::InternalServerError().json(respData);
//         }
//     };
//
//     respData.message = "Ok".to_string();
//     respData.server_message = None;
//     respData.data = Some(circle);
//     return HttpResponse::Ok().json(respData)
//
// }

// connect chat with websocket
#[derive(Debug, Deserialize)]
pub struct WsParams {
    token: String,
}

pub async fn wsocket_chat_connect(
    req: HttpRequest,
    stream: web::Payload,
    data: web::Data<ChatSessions>,
    query_params: web::Query<WsParams>,
    pool: Data<PgPool>,
) -> Result<HttpResponse, Error> {
    let claims = authenticate_websocket_token(&query_params.token)
        .await
        .map_err(|response| actix_web::error::ErrorUnauthorized(response))?;

    let (response, session, mut msg_stream) = handle(&req, stream)?;
    actix_web::rt::spawn(async move {
        chat_ws_service(
            session,
            msg_stream,
            claims.user_name.to_owned(),
            data,
            &pool,
        )
        .await;
    });

    Ok(response)
}

async fn authenticate_websocket_token(token: &str) -> Result<Claims, actix_web::Error> {
    decode_token(token.to_string())
        .map_err(|_| actix_web::error::ErrorUnauthorized("Invalid or expired token"))
}

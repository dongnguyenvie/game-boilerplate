//! `rb_mod_admin` reads members for the console search and detail: one slot per providing
//! module. The users module provides the directory and the account / member / sessions sections;
//! a game module that owns member data (match history, ...) adds its own section here.

use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::enums::MemberStatus;
use rb_kernel_core::{AppError, Page};
use rb_kernel_platform::Deps;
use rb_mod_admin::app::{Consumers, DetailSection, UserDirectory, UserListItem, UserSearch};
use rb_mod_users::{AdminDirectoryProvider, AdminSearch, UsersModule};

/// The member directory of the console: the users [`AdminDirectoryProvider`].
pub struct AdminUsers {
    users: Arc<AdminDirectoryProvider>,
}

#[async_trait]
impl UserDirectory for AdminUsers {
    async fn search(&self, q: UserSearch) -> Result<Page<UserListItem>, AppError> {
        let page = self
            .users
            .search(AdminSearch {
                query: q.query,
                status: q.status,
                can_see_private: q.can_see_private,
                page: q.page,
            })
            .await?;
        Ok(Page {
            data: page
                .data
                .into_iter()
                .map(|r| UserListItem {
                    id: r.id,
                    email: r.email,
                    first_name: r.first_name,
                    status: serde_json::from_value(serde_json::Value::String(r.status))
                        .unwrap_or(MemberStatus::Active),
                    deleted: r.deleted,
                    created_at: r.created_at,
                })
                .collect(),
            page_info: page.page_info,
        })
    }

    async fn exists(&self, user_id: &str) -> Result<bool, AppError> {
        self.users.exists(user_id).await
    }
}

/// A users section of the detail, served by the users provider.
struct UsersSection {
    name: &'static str,
    users: Arc<AdminDirectoryProvider>,
}

#[async_trait]
impl DetailSection for UsersSection {
    fn name(&self) -> &'static str {
        self.name
    }

    async fn load(
        &self,
        user_id: &str,
        can_see_private: bool,
    ) -> Result<serde_json::Value, AppError> {
        match self.name {
            "account" => self.users.account(user_id, can_see_private).await,
            "member" => self.users.member(user_id).await,
            _ => self.users.sessions(user_id, can_see_private).await,
        }
    }
}

/// The providers of `rb_mod_admin`: one section per module that owns member data.
pub fn consumers(deps: &Deps) -> Consumers {
    // Builds the provider on its own users module: the constructors only wire structs.
    let users = UsersModule::new(deps, crate::modules::users_consumers(deps)).admin_directory();
    let own = |name| {
        Arc::new(UsersSection {
            name,
            users: users.clone(),
        }) as Arc<dyn DetailSection>
    };
    Consumers {
        users: Arc::new(AdminUsers {
            users: users.clone(),
        }),
        sections: vec![own("account"), own("member"), own("sessions")],
    }
}

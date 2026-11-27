use chrono::{DateTime, Utc};
use rb_kernel_core::paging::{self, Page, PageInput};
use rb_kernel_core::{AppError, codes, ids};

use super::{DirectoryCursor, DirectoryQuery, UseCases};
use crate::domain::User;

/// One member of the directory.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberRow {
    pub id: String,
    pub name: String,
    /// The keyset, not shown.
    pub created_at: DateTime<Utc>,
}

impl From<User> for MemberRow {
    fn from(m: User) -> Self {
        Self {
            name: m.first_name.unwrap_or_default(),
            id: m.id,
            created_at: m.created_at,
        }
    }
}

impl UseCases {
    /// The ACTIVE members, newest first. A malformed cursor is `INVALID_CURSOR`.
    pub async fn members(
        &self,
        viewer_id: &str,
        query: &str,
        page: PageInput,
    ) -> Result<Page<MemberRow>, AppError> {
        let after = match page.after() {
            None => None,
            Some(raw) => {
                let c: DirectoryCursor = paging::decode(raw)?;
                match c.at {
                    Some(at) if ids::valid(&c.id) => Some((at, c.id)),
                    _ => return Err(AppError::bad_request(codes::INVALID_CURSOR, "")),
                }
            }
        };
        let rows = self
            .repo
            .list_directory(
                self.db.conn(),
                &DirectoryQuery {
                    viewer_id: viewer_id.to_owned(),
                    query: query.trim().to_owned(),
                    after,
                    limit: i64::try_from(page.fetch_limit()).unwrap_or(i64::MAX),
                },
            )
            .await?;
        let page = paging::build(rows, &page, |m: &User| DirectoryCursor {
            at: Some(m.created_at),
            id: m.id.clone(),
        })?;
        Ok(Page {
            data: page.data.into_iter().map(Into::into).collect(),
            page_info: page.page_info,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn members_rules() {
        use chrono::TimeDelta;
        use rb_kernel_core::paging::PageInput;
        let h = Harness::new();
        let ids: Vec<String> = (0..5).map(|_| rb_kernel_core::ids::new_string()).collect();
        for (i, id) in ids.iter().enumerate() {
            let mut u = user(id);
            u.created_at += TimeDelta::minutes(i64::try_from(i).unwrap());
            h.repo.put(u);
        }
        let page = |first, after: Option<String>| PageInput { first, after };
        let p1 = h.cases.members("viewer", "", page(2, None)).await.unwrap();
        let got: Vec<&str> = p1.data.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(got, [ids[4].as_str(), ids[3].as_str()], "newest first");
        assert!(p1.page_info.has_next_page);
        let p2 = h
            .cases
            .members("viewer", "", page(2, p1.page_info.end_cursor.clone()))
            .await
            .unwrap();
        let got: Vec<&str> = p2.data.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(got, [ids[2].as_str(), ids[1].as_str()]);
        // the viewer is left out
        let viewer = user("viewer");
        h.repo.put(viewer);
        let p = h
            .cases
            .members("viewer", " ", page(10, None))
            .await
            .unwrap();
        assert!(p.data.iter().all(|m| m.id != "viewer"));
        assert_eq!(p.data.len(), 5);
        assert_eq!(
            h.repo
                .directory_queries
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .query,
            ""
        );
        // malformed cursors
        for bad in ["not base64!", "e30", "eyJBdCI6bnVsbCwiSUQiOiJ4In0"] {
            let e = h
                .cases
                .members("viewer", "", page(2, Some(bad.into())))
                .await
                .unwrap_err();
            assert_eq!(e.code(), rb_kernel_core::codes::INVALID_CURSOR, "{bad}");
        }
    }
}

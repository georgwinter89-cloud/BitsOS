//! The account files sudo reads as Linux's NSS "files" source does: /etc/passwd and /etc/group (init writes both
//! at every boot from its one source, initlib::PASSWD and GROUP).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
}

/// The entries of a passwd text; lines that do not have the seven fields are left out (getpwent skips them too).
pub fn parse_passwd(text: &str) -> Vec<User> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() != 7 {
                return None;
            }
            Some(User { name: f[0].into(), uid: f[2].parse().ok()?, gid: f[3].parse().ok()?, home: f[5].into(), shell: f[6].into() })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

pub fn parse_group(text: &str) -> Vec<Group> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() != 4 {
                return None;
            }
            let members = f[3].split(',').filter(|m| !m.is_empty()).map(String::from).collect();
            Some(Group { name: f[0].into(), gid: f[2].parse().ok()?, members })
        })
        .collect()
}

/// `getgrouplist`: the primary group first, then every group that names the user.
pub fn groups_of(user: &User, groups: &[Group]) -> Vec<u32> {
    let mut v = vec![user.gid];
    for g in groups {
        if g.members.iter().any(|m| *m == user.name) && !v.contains(&g.gid) {
            v.push(g.gid);
        }
    }
    v
}

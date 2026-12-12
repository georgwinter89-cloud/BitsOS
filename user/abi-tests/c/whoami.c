/* WZ (wave 61): the uid guard of `cargo xtask abi-diff`, not a case. It prints the ids it runs with and V2's /data
 * state, which the corpus's rule forbids for a compared program: the harness reads this line on both sides and
 * refuses to diff unless both run as the normal user 1000 (build rule 11), and on V2 waits for /data/home/1000
 * before the pass in the user's own surroundings. `parse_cases` leaves it out (host/xtask/src/abi_diff/uid.rs). */
#define _GNU_SOURCE
#include <grp.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(void) {
    gid_t g[256];
    int n = getgroups(256, g);
    printf("uid=%u euid=%u gid=%u egid=%u groups=", (unsigned)getuid(), (unsigned)geteuid(), (unsigned)getgid(), (unsigned)getegid());
    if (n < 0) {
        printf("error");
    } else if (n == 0) {
        printf("-");
    }
    for (int i = 0; i < n; i++)
        printf("%s%u", i ? "," : "", (unsigned)g[i]);
    char state[128] = "none";
    FILE *f = fopen("/run/bitsos/data-state", "r");
    if (f) {
        if (!fgets(state, sizeof state, f))
            strcpy(state, "empty");
        fclose(f);
        state[strcspn(state, "\n")] = 0;
    }
    printf(" data-state=%s\n", state);
    return n < 0 ? 1 : 0;
}

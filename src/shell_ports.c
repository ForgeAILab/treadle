#include <libproc.h>
#include <sys/proc_info.h>
#include <arpa/inet.h>
#include <stdlib.h>

int treadle_listening_ports(int pid, uint16_t *ports, int capacity) {
    int size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (size <= 0 || size > 8 * 1024 * 1024) return 0;
    size += 32 * (int)sizeof(struct proc_fdinfo);
    struct proc_fdinfo *fds = calloc(1, size);
    if (!fds) return 0;
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, size);
    int count = 0;
    for (int i = 0; i < bytes / (int)sizeof(*fds) && count < capacity; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo info = {0};
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO,
                           &info, sizeof(info)) != (int)sizeof(info)) continue;
        if (info.psi.soi_kind != SOCKINFO_TCP ||
            (info.psi.soi_family != AF_INET && info.psi.soi_family != AF_INET6) ||
            info.psi.soi_proto.pri_tcp.tcpsi_state != TSI_S_LISTEN) continue;
        uint16_t port = ntohs((uint16_t)info.psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport);
        if (port) ports[count++] = port;
    }
    free(fds);
    return count;
}

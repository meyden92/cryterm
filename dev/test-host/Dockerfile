# The Host for development and tests, started by compose.yaml.
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install --yes --no-install-recommends bash htop openssh-server procps tmux vim \
    && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* \
    && useradd --create-home --shell /bin/bash --password '*' dev \
    && useradd --create-home --shell /bin/bash guest \
    # A development value, never used anywhere else.
    && echo guest:development-only | chpasswd \
    # Tests that run at the same time must not find each other's files.
    && echo 'HOME=$(mktemp -d) && cd' >> /home/dev/.bashrc
COPY --chown=dev:dev examples /home/dev/
RUN chmod 755 /home/dev/backup.sh \
    && cd /home/dev \
    && ln -s nginx.conf current.conf \
    && mkdir many private \
    && touch many/log-$(seq --separator=.txt\ many/log- 2000).txt \
    && chown --recursive --no-dereference dev:dev many private current.conf \
    && chmod 000 private secret.txt
COPY sshd_config /etc/ssh/sshd_config
COPY start.sh /usr/local/bin/start-test-host
EXPOSE 22
CMD ["start-test-host"]

FROM node:22-alpine

WORKDIR /app
COPY package.json schema.sql ./
COPY src ./src

ENV HOST=0.0.0.0
ENV PORT=8787
ENV DATA_DIR=/data

VOLUME ["/data"]
EXPOSE 8787

CMD ["node", "src/server.mjs"]

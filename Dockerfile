FROM node:24-bookworm-slim AS web
WORKDIR /source/web
COPY web/package*.json ./
RUN npm ci --ignore-scripts
COPY web/ ./
RUN npm run build

FROM mcr.microsoft.com/dotnet/sdk:10.0-noble AS build
WORKDIR /source
COPY src/ src/
COPY third_party/ third_party/
COPY --from=web /source/src/Tong.Bot/wwwroot/ src/Tong.Bot/wwwroot/
RUN dotnet publish src/Tong.Bot/Tong.Bot.csproj -c Release -o /app --self-contained false -p:IsAotCompatible=false

FROM mcr.microsoft.com/dotnet/aspnet:10.0-noble
WORKDIR /app
COPY --from=build /app/ ./
ENV ASPNETCORE_URLS=http://0.0.0.0:8080 TONG_BOT_DATA=/data
RUN mkdir /data && chown "$APP_UID:$APP_UID" /data && chmod 700 /data
USER $APP_UID
EXPOSE 8080
ENTRYPOINT ["dotnet", "Tong.Bot.dll"]
